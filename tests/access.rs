mod common;

use std::path::{Path, PathBuf};
use std::str::FromStr;

use serv::access::{
    Access, Caller, DirError, Grants, Op, Ops, Password, ReadFilter, Rule, Scheme, User, UserError,
    Users, check_name, parse_dir,
};

fn user(name: &str, password: &str) -> User {
    User {
        name: name.into(),
        password: Some(password.into()),
    }
}

fn three() -> Users {
    Users::new(vec![
        user("alice", "pw1"),
        user("bob", "pw:2"),
        user("carol", ""),
    ])
    .unwrap()
}

fn signed_in(name: &str) -> Option<Caller> {
    Some(Caller::User(name.into()))
}

#[test]
fn caller_name() {
    assert_eq!(Caller::Anonymous.name(), None);
    assert_eq!(Caller::User("alice".into()).name(), Some("alice"));
}

#[test]
fn parse_splits_at_the_first_colon() {
    assert_eq!(User::parse("a:b").unwrap(), user("a", "b"));
    assert_eq!(User::parse("a:b:c").unwrap(), user("a", "b:c"));
    assert_eq!(User::parse("a:").unwrap(), user("a", ""));
    assert_eq!(User::parse("alice").unwrap_err(), UserError::MissingColon);
}

#[test]
fn parse_allows_an_empty_name_that_users_new_refuses() {
    let u = User::parse(":b").unwrap();
    assert_eq!(u, user("", "b"));
    assert_eq!(Users::new(vec![u]).unwrap_err(), UserError::EmptyName);
}

#[test]
fn missing_colon_message_does_not_echo_the_value() {
    let msg = User::parse("hunter2").unwrap_err().to_string();
    assert!(!msg.contains("hunter2"), "{msg}");
}

#[test]
fn check_name_rules() {
    assert_eq!(check_name(""), Err(UserError::EmptyName));
    assert_eq!(check_name("a:b"), Err(UserError::ColonInName));
    for bad in ["a\nb", "a\rb", "a\tb", "a\0b", "a\x1b[31mb", "\u{85}"] {
        assert_eq!(check_name(bad), Err(UserError::ControlInName), "{bad:?}");
    }
    assert!(matches!(check_name("anyone"), Err(UserError::Reserved(n)) if n == "anyone"));
    assert!(matches!(check_name("users"), Err(UserError::Reserved(n)) if n == "users"));
    for ok in ["Anyone", "user", "a b"] {
        assert!(check_name(ok).is_ok(), "{ok}");
    }
}

#[test]
fn name_errors_do_not_echo_the_name() {
    // `--username alice:s3cret` is a password in the wrong flag; a newline name is a forged line.
    for bad in ["alice:s3cret", "alice\nforged"] {
        let msg = check_name(bad).unwrap_err().to_string();
        assert!(!msg.contains("alice") && !msg.contains("s3cret"), "{msg}");
    }
}

#[test]
fn users_new_refuses_a_duplicate_and_names_it() {
    let err = Users::new(vec![user("a", "1"), user("b", "2"), user("a", "3")]).unwrap_err();
    assert_eq!(err, UserError::Duplicate("a".into()));
    assert!(err.to_string().contains("\"a\""), "{err}");
}

#[test]
fn users_new_checks_every_name() {
    assert!(Users::new(vec![user("ok", "1"), user("anyone", "2")]).is_err());
    assert!(Users::new(vec![user("a:b", "1")]).is_err());
}

#[test]
fn users_accessors() {
    let users = three();
    assert_eq!(users.len(), 3);
    assert!(!users.is_empty());
    assert_eq!(users.names().collect::<Vec<_>>(), ["alice", "bob", "carol"]);
    assert!(Users::default().is_empty());
}

#[test]
fn verify_signs_each_user_in() {
    let users = three();
    assert_eq!(users.verify(b"alice", b"pw1"), signed_in("alice"));
    assert_eq!(users.verify(b"bob", b"pw:2"), signed_in("bob"));
    assert_eq!(users.verify(b"carol", b""), signed_in("carol"));
}

#[test]
fn verify_refuses_everything_else() {
    let users = three();
    assert_eq!(users.verify(b"alice", b"wrong"), None);
    assert_eq!(
        users.verify(b"alice", b"pw:2"),
        None,
        "another user's password"
    );
    assert_eq!(users.verify(b"mallory", b"pw1"), None);
    assert_eq!(users.verify(b"alic", b"pw1"), None, "prefix of a real name");
    assert_eq!(
        users.verify(b"alice", b"pw"),
        None,
        "prefix of the password"
    );
    assert_eq!(users.verify(b"", b""), None);
    assert_eq!(Users::default().verify(b"alice", b"pw1"), None);
}

#[test]
fn debug_never_prints_the_password() {
    let u = user("alice", "s3cret");
    let shown = format!("{u:?}");
    assert!(shown.contains("alice"), "{shown}");
    assert!(!shown.contains("s3cret"), "{shown}");

    let users = Users::new(vec![u]).unwrap();
    let shown = format!("{users:?}");
    assert!(shown.contains("alice"), "{shown}");
    assert!(!shown.contains("s3cret"), "{shown}");
}

#[test]
fn op_names_and_order() {
    let names: Vec<_> = Op::ALL.iter().map(|op| op.name()).collect();
    assert_eq!(
        names,
        ["read", "upload", "mkdir", "rename", "delete", "edit"]
    );
    assert_eq!(Op::Mkdir.to_string(), "mkdir");
    assert_eq!(
        Op::WRITE,
        [Op::Upload, Op::Mkdir, Op::Rename, Op::Delete, Op::Edit]
    );
}

#[test]
fn ops_constants() {
    assert!(Ops::NONE.is_empty());
    assert_eq!(Ops::default(), Ops::NONE);
    assert_eq!(Ops::READ.iter().collect::<Vec<_>>(), [Op::Read]);
    assert_eq!(Ops::WRITE.iter().collect::<Vec<_>>(), Op::WRITE);
    assert_eq!(Ops::ALL.iter().collect::<Vec<_>>(), Op::ALL);
    assert!(!Ops::WRITE.contains(Op::Read));
}

#[test]
fn ops_set_operations() {
    let s = Ops::of(Op::Delete).with(Op::Upload);
    assert!(s.contains(Op::Delete) && s.contains(Op::Upload));
    assert!(!s.contains(Op::Mkdir) && !s.is_empty());
    assert_eq!(s.union(Ops::READ).iter().count(), 3);
    assert_eq!(Ops::NONE.union(Ops::NONE), Ops::NONE);
}

#[test]
fn ops_any_write() {
    assert!(!Ops::NONE.any_write());
    assert!(!Ops::READ.any_write());
    assert!(Ops::READ.with(Op::Rename).any_write());
    assert!(Ops::WRITE.any_write());
}

#[test]
fn ops_iterate_in_the_fixed_order() {
    let s = Ops::NONE
        .with(Op::Delete)
        .with(Op::Read)
        .with(Op::Mkdir)
        .with(Op::Upload);
    assert_eq!(
        s.iter().collect::<Vec<_>>(),
        [Op::Read, Op::Upload, Op::Mkdir, Op::Delete]
    );
}

#[test]
fn ops_serialize_as_names() {
    let json = |o: Ops| serde_json::to_value(o).unwrap();
    assert_eq!(
        json(Ops::READ.with(Op::Upload)),
        serde_json::json!(["read", "upload"])
    );
    assert_eq!(json(Ops::NONE), serde_json::json!([]));
    assert_eq!(
        json(Ops::ALL),
        serde_json::json!(["read", "upload", "mkdir", "rename", "delete", "edit"])
    );
}

#[test]
fn ops_debug_lists_names() {
    assert_eq!(
        format!("{:?}", Ops::READ.with(Op::Mkdir)),
        r#"["read", "mkdir"]"#
    );
}

fn alice() -> Caller {
    Caller::User("alice".into())
}

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

fn root() -> &'static Path {
    Path::new("")
}

fn table(a: &Access) -> Vec<(String, Ops, Ops)> {
    a.rules()
        .map(|r| (r.to_string(), r.grants.anyone, r.grants.users))
        .collect()
}

#[test]
fn access_no_flags_no_users() {
    let a = Access::from_flags(Ops::NONE, &[], false);
    assert_eq!(table(&a), [("/".into(), Ops::READ, Ops::NONE)]);
    assert_eq!(a.ops(&Caller::Anonymous, root()), Ops::READ);
    assert!(!a.any_write());
    assert!(!a.open_write());
}

#[test]
fn access_all_flags_no_users() {
    let a = Access::from_flags(Ops::WRITE, &[], false);
    assert_eq!(a.ops(&Caller::Anonymous, root()), Ops::ALL);
    assert_eq!(a.ops(&alice(), root()), Ops::ALL);
    assert_eq!(a.ops(&Caller::Anonymous, Path::new("x/y")), Ops::ALL);
    assert!(a.any_write());
    assert!(a.open_write());
}

#[test]
fn access_no_flags_with_users() {
    let a = Access::from_flags(Ops::NONE, &[], true);
    assert_eq!(table(&a), [("/".into(), Ops::NONE, Ops::READ)]);
    assert_eq!(a.ops(&alice(), root()), Ops::READ);
    assert_eq!(a.ops(&Caller::Anonymous, root()), Ops::NONE);
    assert!(!a.can(&Caller::Anonymous, root(), Op::Read));
    assert!(!a.any_write());
    assert!(!a.open_write());
}

#[test]
fn access_all_flags_with_users() {
    let a = Access::from_flags(Ops::WRITE, &[], true);
    assert_eq!(a.ops(&alice(), root()), Ops::ALL);
    assert_eq!(a.ops(&Caller::Anonymous, root()), Ops::NONE);
    assert!(a.any_write());
    assert!(!a.open_write());
}

#[test]
fn access_upload_only() {
    let a = Access::from_flags(Ops::of(Op::Upload), &[], false);
    let c = Caller::Anonymous;
    assert!(a.can(&c, root(), Op::Read));
    assert!(a.can(&c, root(), Op::Upload));
    assert!(!a.can(&c, root(), Op::Mkdir));
    assert!(!a.can(&c, root(), Op::Rename));
    assert!(!a.can(&c, root(), Op::Delete));
    assert!(a.any_write());
    assert!(a.open_write());
}

#[test]
fn access_one_folder() {
    let up = Ops::READ.with(Op::Upload);
    let a = Access::from_flags(Ops::NONE, &[(p("inbox"), Ops::of(Op::Upload))], false);
    assert_eq!(
        table(&a),
        [
            ("/".into(), Ops::READ, Ops::NONE),
            ("/inbox".into(), up, Ops::NONE)
        ]
    );
    let anon = Caller::Anonymous;
    assert_eq!(a.ops(&anon, root()), Ops::READ);
    assert_eq!(a.ops(&anon, Path::new("inbox")), up);
    assert_eq!(a.ops(&anon, Path::new("inbox/sub")), up);
    assert_eq!(a.ops(&anon, Path::new("other")), Ops::READ);
    assert!(a.any_write() && a.open_write());
}

#[test]
fn access_everywhere_plus_a_folder() {
    let a = Access::from_flags(
        Ops::of(Op::Upload),
        &[(p("trash"), Ops::of(Op::Delete))],
        false,
    );
    assert_eq!(
        a.ops(&Caller::Anonymous, root()),
        Ops::READ.with(Op::Upload)
    );
    assert_eq!(
        a.ops(&Caller::Anonymous, Path::new("trash")),
        Ops::READ.with(Op::Upload).with(Op::Delete)
    );
}

#[test]
fn access_folders_with_users_grant_to_users() {
    let a = Access::from_flags(Ops::NONE, &[(p("inbox"), Ops::of(Op::Upload))], true);
    assert_eq!(a.ops(&Caller::Anonymous, Path::new("inbox")), Ops::NONE);
    assert_eq!(
        a.ops(&alice(), Path::new("inbox")),
        Ops::READ.with(Op::Upload)
    );
    assert_eq!(a.ops(&alice(), root()), Ops::READ);
    assert!(a.any_write());
    assert!(!a.open_write());
}

#[test]
fn nested_folders_build_shallowest_first_in_any_order() {
    let folders = [
        (p("a"), Ops::of(Op::Upload)),
        (p("a/b"), Ops::of(Op::Delete)),
    ];
    let reversed = [folders[1].clone(), folders[0].clone()];
    for given in [&folders[..], &reversed[..]] {
        let a = Access::from_flags(Ops::NONE, given, false);
        let up = Ops::READ.with(Op::Upload);
        assert_eq!(
            table(&a),
            [
                ("/".into(), Ops::READ, Ops::NONE),
                ("/a".into(), up, Ops::NONE),
                ("/a/b".into(), up.with(Op::Delete), Ops::NONE),
            ]
        );
    }
}

#[test]
fn the_same_folder_twice_merges() {
    let a = Access::from_flags(
        Ops::NONE,
        &[
            (p("in"), Ops::of(Op::Upload)),
            (p("in"), Ops::of(Op::Delete)),
        ],
        false,
    );
    assert_eq!(
        table(&a),
        [
            ("/".into(), Ops::READ, Ops::NONE),
            (
                "/in".into(),
                Ops::READ.with(Op::Upload).with(Op::Delete),
                Ops::NONE
            )
        ]
    );
}

#[test]
fn an_empty_folder_path_merges_into_the_root() {
    let a = Access::from_flags(Ops::NONE, &[(p(""), Ops::of(Op::Upload))], false);
    assert_eq!(
        table(&a),
        [("/".into(), Ops::READ.with(Op::Upload), Ops::NONE)]
    );
}

#[test]
fn a_rule_covers_its_folder_and_below_but_not_look_alikes() {
    let a = Access::from_flags(Ops::NONE, &[(p("a"), Ops::of(Op::Upload))], false);
    let up = Ops::READ.with(Op::Upload);
    let anon = Caller::Anonymous;
    assert_eq!(a.ops(&anon, Path::new("a")), up);
    assert_eq!(a.ops(&anon, Path::new("a/b")), up);
    assert_eq!(a.ops(&anon, Path::new("ab")), Ops::READ);
    assert_eq!(a.ops(&anon, Path::new("b/a")), Ops::READ);
    assert_eq!(a.rule_for(Path::new("a/b")).to_string(), "/a");
    assert_eq!(a.rule_for(Path::new("ab")).to_string(), "/");
}

#[test]
fn ops_at_intersects_and_falls_back_to_the_asked_path() {
    let a = Access::from_flags(Ops::NONE, &[(p("inbox"), Ops::of(Op::Upload))], false);
    let anon = Caller::Anonymous;
    let inbox = Path::new("inbox");
    let other = Path::new("other");
    assert_eq!(
        a.ops_at(&anon, inbox, Some(inbox)),
        Ops::READ.with(Op::Upload)
    );
    assert_eq!(a.ops_at(&anon, inbox, Some(other)), Ops::READ);
    assert_eq!(a.ops_at(&anon, other, Some(inbox)), Ops::READ);
    assert_eq!(a.ops_at(&anon, inbox, None), Ops::READ.with(Op::Upload));
    assert_eq!(a.ops_at(&anon, other, None), Ops::READ);
}

#[test]
fn anywhere_questions_see_a_folder_only_grant() {
    let a = Access::from_flags(Ops::NONE, &[(p("inbox"), Ops::of(Op::Upload))], false);
    assert_eq!(
        a.ops_anywhere(&Caller::Anonymous),
        Ops::READ.with(Op::Upload)
    );
    assert!(a.any_write() && a.open_write());

    let a = Access::from_flags(Ops::NONE, &[(p("inbox"), Ops::of(Op::Upload))], true);
    assert_eq!(a.ops_anywhere(&Caller::Anonymous), Ops::NONE);
    assert_eq!(a.ops_anywhere(&alice()), Ops::READ.with(Op::Upload));
    assert!(a.any_write());
    assert!(!a.open_write());
}

#[test]
fn has_rule_within_sees_the_folder_and_its_ancestors() {
    let a = Access::from_flags(Ops::NONE, &[(p("a/b"), Ops::of(Op::Upload))], false);
    for yes in ["", "a", "a/b"] {
        assert!(a.has_rule_within(Path::new(yes)), "{yes:?}");
    }
    for no in ["c", "a/c", "a/b/c", "ab"] {
        assert!(!a.has_rule_within(Path::new(no)), "{no:?}");
    }
}

#[test]
fn parse_dir_normalizes() {
    for same in [
        "inbox",
        "/inbox",
        "inbox/",
        "./inbox",
        "/inbox/",
        "./inbox/.",
    ] {
        assert_eq!(parse_dir(same), Ok(p("inbox")), "{same}");
    }
    for same in ["a/b", "a//b", "a/./b", "/a/b/"] {
        assert_eq!(parse_dir(same), Ok(p("a/b")), "{same}");
    }
    for root in ["/", ".", "./", "//"] {
        assert_eq!(parse_dir(root), Ok(p("")), "{root}");
    }
}

#[test]
fn parse_dir_refuses() {
    assert_eq!(parse_dir(""), Err(DirError::Empty));
    assert_eq!(parse_dir("a/../b"), Err(DirError::ParentSegment));
    assert_eq!(parse_dir(".."), Err(DirError::ParentSegment));
    assert!(!DirError::Empty.to_string().is_empty());
}

#[test]
fn ops_intersect() {
    let a = Ops::READ.with(Op::Upload).with(Op::Delete);
    let b = Ops::READ.with(Op::Delete).with(Op::Mkdir);
    assert_eq!(a.intersect(b), Ops::READ.with(Op::Delete));
    assert_eq!(a.intersect(Ops::NONE), Ops::NONE);
    assert_eq!(a.intersect(a), a);
}

#[test]
fn caller_of_extensions() {
    let mut ext = axum::http::Extensions::new();
    assert_eq!(Caller::of(&ext), Caller::Anonymous);
    ext.insert(alice());
    assert_eq!(Caller::of(&ext), alice());
}

// ---- hashed passwords ----

const ABC_256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const ABC_512: &str = "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f";
const PW1_256: &str = "c592df4a86933b92addc9842402ddf198c638ea9be58916ee6e3734e1e3152f8";

fn hashed(name: &str, scheme: Scheme, password: &str) -> User {
    user(name, &scheme.hash(password.as_bytes()))
}

#[test]
fn scheme_hash_matches_known_vectors() {
    assert_eq!(Scheme::Sha256.hash(b"abc"), format!("sha256:{ABC_256}"));
    assert_eq!(Scheme::Sha512.hash(b"abc"), format!("sha512:{ABC_512}"));
    assert_eq!(Scheme::Sha256.hash(b"pw1"), format!("sha256:{PW1_256}"));
}

#[test]
fn scheme_names_and_lengths() {
    assert_eq!(Scheme::Sha256.name(), "sha256");
    assert_eq!(Scheme::Sha512.name(), "sha512");
    assert_eq!(Scheme::Sha256.hex_len(), 64);
    assert_eq!(Scheme::Sha512.hex_len(), 128);
    assert_eq!(Scheme::Sha512.to_string(), "sha512");
    assert_eq!(
        Scheme::ALL,
        [Scheme::Argon2id, Scheme::Sha256, Scheme::Sha512]
    );
}

#[test]
fn scheme_from_str_takes_supported_names() {
    assert_eq!(Scheme::from_str("argon2id"), Ok(Scheme::Argon2id));
    assert_eq!(Scheme::from_str("sha256"), Ok(Scheme::Sha256));
    assert_eq!(Scheme::from_str("sha512"), Ok(Scheme::Sha512));
    assert_eq!(Scheme::from_str("SHA256"), Ok(Scheme::Sha256));
    assert_eq!(Scheme::from_str("Sha512"), Ok(Scheme::Sha512));
    for bad in ["", "md5", "sha384", "sha256:", " sha256"] {
        let e = Scheme::from_str(bad).unwrap_err();
        assert!(e.contains("sha256") && e.contains("sha512"), "{bad}: {e}");
    }
}

#[test]
fn parse_round_trips_a_hash() {
    for scheme in Scheme::ALL {
        let p = Password::parse(&scheme.hash(b"pw")).unwrap();
        assert_eq!(p.scheme(), scheme);
        let users = Users::new(vec![hashed("a", scheme, "pw")]).unwrap();
        assert!(users.verify(b"a", b"pw").is_some());
    }
}

#[test]
fn hashed_users_sign_in_with_the_real_password_only() {
    let users = Users::new(vec![
        hashed("alice", Scheme::Sha256, "pw1"),
        hashed("bob", Scheme::Sha512, "pw2"),
    ])
    .unwrap();
    assert_eq!(users.verify(b"alice", b"pw1"), signed_in("alice"));
    assert_eq!(users.verify(b"bob", b"pw2"), signed_in("bob"));

    let alice_hash = Scheme::Sha256.hash(b"pw1");
    let bob_hash = Scheme::Sha512.hash(b"pw2");
    assert_eq!(users.verify(b"alice", alice_hash.as_bytes()), None);
    assert_eq!(users.verify(b"alice", PW1_256.as_bytes()), None);
    assert_eq!(users.verify(b"bob", bob_hash.as_bytes()), None);
    assert_eq!(users.verify(b"alice", b"wrong"), None);
    assert_eq!(users.verify(b"alice", b"pw2"), None);
    assert_eq!(users.verify(b"bob", b"pw1"), None);
    assert_eq!(users.verify(b"alice", b""), None);
}

#[test]
fn mixed_lists_sign_every_user_in() {
    let users = Users::new(vec![
        user("plain", "pw0"),
        hashed("one", Scheme::Sha256, "pw1"),
        hashed("two", Scheme::Sha512, "pw2"),
    ])
    .unwrap();
    for (name, pw) in [("plain", "pw0"), ("one", "pw1"), ("two", "pw2")] {
        assert_eq!(
            users.verify(name.as_bytes(), pw.as_bytes()),
            signed_in(name),
            "{name}"
        );
    }
    assert_eq!(users.verify(b"plain", b"pw1"), None);
    assert_eq!(users.verify(b"one", b"pw0"), None);
}

#[test]
fn upper_case_hex_and_scheme_names_are_accepted() {
    for text in [
        format!("sha256:{}", ABC_256.to_uppercase()),
        format!("SHA256:{ABC_256}"),
        format!("Sha256:{}", ABC_256.to_uppercase()),
    ] {
        let users = Users::new(vec![user("a", &text)]).unwrap();
        assert!(users.verify(b"a", b"abc").is_some(), "{text}");
        assert!(users.verify(b"a", text.as_bytes()).is_none(), "{text}");
    }
    let text = format!("SHA512:{}", ABC_512.to_uppercase());
    let users = Users::new(vec![user("a", &text)]).unwrap();
    assert!(users.verify(b"a", b"abc").is_some());
}

#[test]
fn malformed_hashes_are_refused_without_echoing_the_value() {
    let cases = [
        (
            "too short",
            format!("sha256:{}", &ABC_256[..63]),
            "sha256",
            "64",
        ),
        ("too long", format!("sha256:{ABC_256}0"), "sha256", "64"),
        (
            "non-hex",
            format!("sha256:{}g", &ABC_256[..63]),
            "sha256",
            "64",
        ),
        ("nothing after", "sha256:".to_string(), "sha256", "64"),
        (
            "sha512 prefix, 64 chars",
            format!("sha512:{ABC_256}"),
            "sha512",
            "128",
        ),
        (
            "short sha512",
            format!("sha512:{}", &ABC_512[..127]),
            "sha512",
            "128",
        ),
        (
            "leading space",
            format!("sha256: {}", &ABC_256[1..]),
            "sha256",
            "64",
        ),
        (
            "trailing space",
            format!("sha256:{} ", ABC_256),
            "sha256",
            "64",
        ),
        (
            "upper-case name, short",
            "SHA512:abcd".to_string(),
            "sha512",
            "128",
        ),
    ];
    for (what, text, scheme, len) in cases {
        let err = Users::new(vec![user("a", &text)]).unwrap_err();
        assert!(matches!(err, UserError::Password(_)), "{what}: {err:?}");
        let msg = err.to_string();
        assert!(msg.contains(scheme) && msg.contains(len), "{what}: {msg}");
        assert!(msg.contains("--hash-password"), "{what}: {msg}");
        let rest = text.split_once(':').unwrap().1;
        if !rest.is_empty() {
            assert!(!msg.contains(rest), "{what}: {msg}");
        }
        assert!(Password::parse(&text).is_err(), "{what}");
    }
}

#[test]
fn other_passwords_stay_plain() {
    for text in [
        "sha1:abc",
        "sha256",
        "xsha256:abc",
        "sha384:abc",
        "sha25:abc",
        "sha256abc",
        "md5:abc",
        "$6$salt$hash",
        " sha256:abc",
        "éa",
        "\u{1F600}sha256:abc",
        "sha2é:abc",
        "sha256\u{FF1A}abc",
    ] {
        let users = Users::new(vec![user("a", text)]).unwrap();
        assert!(users.verify(b"a", text.as_bytes()).is_some(), "{text}");
        assert!(users.verify(b"a", b"other").is_none(), "{text}");
    }
}

#[test]
fn debug_shows_no_digest() {
    let hash = Scheme::Sha256.hash(b"pw1");
    let p = Password::parse(&hash).unwrap();
    assert_eq!(format!("{p:?}"), "Password(sha256)");
    assert_eq!(
        format!("{:?}", Password::parse(&Scheme::Sha512.hash(b"x")).unwrap()),
        "Password(sha512)"
    );
    let plain = format!("{:?}", Password::parse("hunter2").unwrap());
    assert!(
        !plain.contains("hunter2") && !plain.contains(PW1_256),
        "{plain}"
    );

    let users = Users::new(vec![user("alice", &hash), user("bob", "hunter2")]).unwrap();
    let shown = format!("{users:?}");
    assert!(
        !shown.contains(PW1_256) && !shown.contains("hunter2"),
        "{shown}"
    );
}

fn rule(folder: &str, grants: Grants) -> Rule {
    Rule {
        folder: p(folder),
        grants,
    }
}

fn who(name: &str) -> Caller {
    Caller::User(name.into())
}

#[test]
fn a_named_grant_reaches_that_user_only() {
    let g = Grants {
        anyone: Ops::READ,
        users: Ops::of(Op::Upload),
        names: vec![("alice".into(), Ops::ALL)],
    };
    assert_eq!(g.for_caller(&Caller::Anonymous), Ops::READ);
    assert_eq!(g.for_caller(&who("alice")), Ops::ALL);
    assert_eq!(g.for_caller(&who("bob")), Ops::READ.with(Op::Upload));
    // The name must match exactly.
    assert_eq!(g.for_caller(&who("Alice")), Ops::READ.with(Op::Upload));
}

#[test]
fn grants_builders_and_union() {
    assert!(Grants::default().is_empty());
    assert!(!Grants::anyone(Ops::READ).is_empty());
    assert!(!Grants::users(Ops::READ).is_empty());
    assert!(!Grants::named("alice", Ops::READ).is_empty());
    assert!(Grants::named("alice", Ops::NONE).is_empty());

    let a = Grants::anyone(Ops::READ).with_named("alice", Ops::READ);
    let b = Grants::users(Ops::of(Op::Upload))
        .with_named("alice", Ops::of(Op::Delete))
        .with_named("bob", Ops::ALL);
    let u = a.union(&b);
    assert_eq!(u.anyone, Ops::READ);
    assert_eq!(u.users, Ops::of(Op::Upload));
    assert_eq!(
        u.names,
        [
            ("alice".to_string(), Ops::READ.with(Op::Delete)),
            ("bob".to_string(), Ops::ALL)
        ]
    );
}

#[test]
fn grants_any_write_looks_at_all_three_kinds() {
    assert!(!Grants::default().any_write());
    assert!(!Grants::anyone(Ops::READ).any_write());
    assert!(Grants::anyone(Ops::of(Op::Mkdir)).any_write());
    assert!(Grants::users(Ops::of(Op::Rename)).any_write());
    assert!(Grants::named("alice", Ops::of(Op::Delete)).any_write());
    assert!(!Grants::named("alice", Ops::READ).any_write());
}

#[test]
fn from_rules_replaces_the_rule_above_whole() {
    let a = Access::from_rules(vec![
        rule("", Grants::anyone(Ops::READ).with_named("alice", Ops::ALL)),
        rule(
            "people/bob",
            Grants::named("bob", Ops::ALL).with_named("alice", Ops::ALL),
        ),
    ]);
    let anon = Caller::Anonymous;
    assert_eq!(a.ops(&anon, root()), Ops::READ);
    assert_eq!(a.ops(&who("alice"), Path::new("people")), Ops::ALL);
    // Nothing is inherited: anyone can't read inside the deeper rule.
    assert_eq!(a.ops(&anon, Path::new("people/bob")), Ops::NONE);
    assert_eq!(a.ops(&anon, Path::new("people/bob/x/y")), Ops::NONE);
    assert_eq!(a.ops(&who("bob"), Path::new("people/bob/x")), Ops::ALL);
    assert_eq!(a.ops(&who("bob"), Path::new("people")), Ops::READ);
    assert_eq!(a.rule_count(), 2);
}

#[test]
fn from_rules_sorts_deepest_first_in_any_order() {
    let rules = [
        rule("a/b/c", Grants::named("x", Ops::ALL)),
        rule("", Grants::anyone(Ops::READ)),
        rule("a", Grants::users(Ops::READ)),
        rule("a/b", Grants::anyone(Ops::ALL)),
    ];
    let forward = Access::from_rules(rules.to_vec());
    let mut rev = rules.to_vec();
    rev.reverse();
    let backward = Access::from_rules(rev);
    for path in ["", "a", "a/b", "a/b/c", "a/b/c/d", "ab"] {
        for c in [Caller::Anonymous, who("x")] {
            assert_eq!(
                forward.ops(&c, Path::new(path)),
                backward.ops(&c, Path::new(path))
            );
        }
    }
    let shallow_first: Vec<String> = forward.rules().map(|r| r.to_string()).collect();
    assert_eq!(shallow_first, ["/", "/a", "/a/b", "/a/b/c"]);
    assert_eq!(forward.ops(&Caller::Anonymous, Path::new("ab")), Ops::READ);
}

#[test]
fn from_flag_grants_adds_to_the_rule_above() {
    let a = Access::from_flag_grants(
        Grants::users(Ops::READ),
        &[(p("pub"), Grants::anyone(Ops::READ))],
    );
    let t: Vec<_> = a
        .rules()
        .map(|r| (r.to_string(), r.grants.anyone, r.grants.users))
        .collect();
    assert_eq!(
        t,
        [
            ("/".into(), Ops::NONE, Ops::READ),
            ("/pub".into(), Ops::READ, Ops::READ)
        ]
    );
    // A folder under /pub copies anyone = read.
    let a = Access::from_flag_grants(
        Grants::users(Ops::READ),
        &[
            (p("pub"), Grants::anyone(Ops::READ)),
            (p("pub/in"), Grants::users(Ops::of(Op::Upload))),
        ],
    );
    let inner = a.rule_for(Path::new("pub/in/x"));
    assert_eq!(inner.to_string(), "/pub/in");
    assert_eq!(inner.grants.anyone, Ops::READ);
    assert_eq!(inner.grants.users, Ops::READ.with(Op::Upload));
}

#[test]
fn from_flag_grants_merges_the_same_folder_and_the_root_and_keeps_names() {
    let a = Access::from_flag_grants(
        Grants::anyone(Ops::READ),
        &[
            (p(""), Grants::named("alice", Ops::ALL)),
            (p("x"), Grants::users(Ops::of(Op::Upload))),
            (p("x"), Grants::named("bob", Ops::of(Op::Delete))),
        ],
    );
    assert_eq!(a.rule_count(), 2);
    assert_eq!(a.ops(&who("alice"), root()), Ops::ALL);
    let x = &a.rule_for(Path::new("x")).grants;
    assert_eq!(x.users, Ops::of(Op::Upload));
    // The folder copies the root rule (alice = all) and adds its own grants.
    assert_eq!(
        x.names,
        [
            ("alice".to_string(), Ops::ALL),
            ("bob".to_string(), Ops::of(Op::Delete))
        ]
    );
    assert_eq!(
        a.ops(&who("bob"), Path::new("x")),
        Ops::READ.with(Op::Upload).with(Op::Delete)
    );
    assert_eq!(a.ops(&who("bob"), root()), Ops::READ);
}

#[test]
fn named_grants_count_for_the_any_questions() {
    let a = Access::from_rules(vec![
        rule("", Grants::anyone(Ops::READ)),
        rule("mine", Grants::named("alice", Ops::of(Op::Upload))),
    ]);
    assert!(a.any_write());
    assert!(!a.open_write());
    assert!(a.open_to_anyone());
    assert_eq!(a.ops_anywhere(&who("alice")), Ops::READ.with(Op::Upload));
    assert_eq!(a.ops_anywhere(&who("bob")), Ops::READ);
    assert_eq!(a.ops_anywhere(&Caller::Anonymous), Ops::READ);

    let a = Access::from_rules(vec![rule("", Grants::users(Ops::of(Op::Mkdir)))]);
    assert!(a.any_write());
    assert!(!a.open_write());
    assert!(!a.open_to_anyone());
    assert_eq!(a.rule_count(), 1);

    let a = Access::from_rules(vec![
        rule("", Grants::users(Ops::READ)),
        rule("drop", Grants::anyone(Ops::of(Op::Upload))),
    ]);
    assert!(a.open_write());
    assert!(a.open_to_anyone());
}

/// The standard test tree's rules from the plan: alice and bob, four folders.
fn standard_tree() -> Access {
    Access::from_rules(vec![
        rule("", Grants::anyone(Ops::READ).with_named("alice", Ops::ALL)),
        rule("private", Grants::named("alice", Ops::ALL)),
        rule(
            "people/bob",
            Grants::named("bob", Ops::ALL).with_named("alice", Ops::ALL),
        ),
        rule(
            "drop",
            Grants::anyone(Ops::of(Op::Upload)).with_named("alice", Ops::ALL),
        ),
    ])
}

#[test]
fn read_filter_follows_the_closest_rule_by_whole_segments() {
    let a = standard_tree();
    let anon = a.read_filter(&Caller::Anonymous);
    let alice = a.read_filter(&who("alice"));
    let bob = a.read_filter(&who("bob"));

    // (path, anonymous, alice, bob)
    let cases = [
        ("/", true, true, true),
        ("/a.txt", true, true, true),
        ("/pub/p.txt", true, true, true),
        ("/people", true, true, true),
        ("/people/", true, true, true),
        ("/people/bob", false, true, true),
        ("/people/bob/", false, true, true),
        ("/people/bob/x", false, true, true),
        ("/people/bobby", true, true, true),
        ("/private", false, true, false),
        ("/private/", false, true, false),
        ("/private/s.txt", false, true, false),
        ("/privateer", true, true, true),
        ("/privateer/x", true, true, true),
        ("/drop", false, true, false),
        ("/drop/d.txt", false, true, false),
    ];
    for (path, want_anon, want_alice, want_bob) in cases {
        assert_eq!(anon.allows(path), want_anon, "anonymous at {path}");
        assert_eq!(alice.allows(path), want_alice, "alice at {path}");
        assert_eq!(bob.allows(path), want_bob, "bob at {path}");
        // The same question with a `Path` (no leading `/`).
        let rel = Path::new(path.trim_start_matches('/'));
        assert_eq!(
            anon.allows_path(rel),
            want_anon,
            "anonymous at {path} (Path)"
        );
        assert_eq!(alice.allows_path(rel), want_alice, "alice at {path} (Path)");
        assert_eq!(bob.allows_path(rel), want_bob, "bob at {path} (Path)");
    }
}

#[test]
fn read_filter_agrees_with_access_can() {
    let a = standard_tree();
    let callers = [Caller::Anonymous, who("alice"), who("bob")];
    for caller in &callers {
        let f = a.read_filter(caller);
        for path in [
            "",
            "a.txt",
            "pub/p.txt",
            "people",
            "people/bob",
            "people/bob/b.txt",
            "private/s.txt",
            "drop/d.txt",
            "privateer",
        ] {
            let rel = Path::new(path);
            assert_eq!(f.allows_path(rel), a.can(caller, rel, Op::Read), "{path}");
            assert_eq!(f.allows(&format!("/{path}")), a.can(caller, rel, Op::Read));
        }
    }
}

#[test]
fn read_filter_uniform_answers_only_when_every_rule_agrees() {
    // One rule: always uniform.
    let one = Access::from_rules(vec![rule("", Grants::anyone(Ops::READ))]);
    assert_eq!(one.read_filter(&Caller::Anonymous).uniform(), Some(true));
    let none = Access::from_rules(vec![rule("", Grants::users(Ops::READ))]);
    assert_eq!(none.read_filter(&Caller::Anonymous).uniform(), Some(false));
    assert_eq!(none.read_filter(&who("alice")).uniform(), Some(true));

    // The standard tree differs by caller.
    let a = standard_tree();
    assert_eq!(a.read_filter(&Caller::Anonymous).uniform(), None);
    assert_eq!(a.read_filter(&who("alice")).uniform(), Some(true));
    assert_eq!(a.read_filter(&who("bob")).uniform(), None);

    // Two rules that agree.
    let both = Access::from_rules(vec![
        rule("", Grants::anyone(Ops::READ)),
        rule("x", Grants::anyone(Ops::ALL)),
    ]);
    assert_eq!(both.read_filter(&Caller::Anonymous).uniform(), Some(true));
}

#[test]
fn read_filter_all_allows_everything() {
    let f = ReadFilter::all();
    assert_eq!(f.uniform(), Some(true));
    assert!(f.allows("/"));
    assert!(f.allows("/private/s.txt"));
    assert!(f.allows_path(Path::new("private/s.txt")));
}

#[test]
fn uniform_rights_needs_no_names_and_matching_groups() {
    // `serv --allow-upload` and friends.
    assert!(Access::from_flags(Ops::of(Op::Upload), &[], false).uniform_rights());
    assert!(Access::from_flags(Ops::of(Op::Upload), &[], true).uniform_rights());
    // `anyone` and `users` equal, or one empty.
    let r = |g: Grants| Access::from_rules(vec![rule("", g)]).uniform_rights();
    assert!(r(Grants {
        anyone: Ops::READ,
        users: Ops::READ,
        names: vec![],
    }));
    assert!(r(Grants::anyone(Ops::READ)));
    assert!(r(Grants::users(Ops::ALL)));
    // Different, both non-empty.
    assert!(!r(Grants {
        anyone: Ops::READ,
        users: Ops::ALL,
        names: vec![],
    }));
    // `users` holding more than `anyone` is not uniform.
    assert!(!r(Grants {
        anyone: Ops::READ,
        users: Ops::READ.with(Op::Upload),
        names: vec![],
    }));
    // Different groups in different rules: anonymous and signed-in callers differ.
    assert!(
        !Access::from_rules(vec![
            rule("", Grants::users(Ops::ALL)),
            rule("drop", Grants::anyone(Ops::READ.with(Op::Upload))),
        ])
        .uniform_rights()
    );
    // Any name breaks it.
    assert!(!r(Grants::named("alice", Ops::READ)));
    assert!(!standard_tree().uniform_rights());
}

#[test]
fn sandboxed_when_a_limited_caller_can_upload() {
    let sandboxed = |grants: Grants| {
        let a = Access::from_rules(vec![rule("", grants)]);
        a.sandboxed(Path::new("x"))
    };

    // `serv --allow-upload`: uniform, so never.
    let flags = Access::from_flags(Ops::of(Op::Upload), &[], false);
    assert!(!flags.sandboxed(Path::new("")));
    assert!(!flags.sandboxed(Path::new("x/y")));

    // `anyone = read, users = all`: the only uploaders hold everything a viewer holds.
    assert!(!sandboxed(Grants {
        anyone: Ops::READ,
        users: Ops::ALL,
        names: vec![],
    }));
    // The drop box.
    assert!(sandboxed(
        Grants::anyone(Ops::of(Op::Upload)).with_named("alice", Ops::ALL)
    ));
    // `users = read` and `alice = write`: alice holds read ∪ write = all.
    assert!(!sandboxed(
        Grants::users(Ops::READ).with_named("alice", Ops::WRITE)
    ));
    // `anyone = read, users = [read, upload]`.
    assert!(sandboxed(Grants {
        anyone: Ops::READ,
        users: Ops::READ.with(Op::Upload),
        names: vec![],
    }));
    // A named user with upload and not the rest, while another user holds more.
    assert!(sandboxed(
        Grants::anyone(Ops::READ)
            .with_named("bob", Ops::of(Op::Upload))
            .with_named("alice", Ops::ALL)
    ));
}

#[test]
fn sandboxed_when_anonymous_and_signed_in_callers_differ_between_rules() {
    // The drop box next to `users = all`: anonymous can upload to /drop, and a signed-in
    // caller who opens the page holds `all` at the root.
    let a = Access::from_rules(vec![
        rule("", Grants::users(Ops::ALL)),
        rule("drop", Grants::anyone(Ops::READ.with(Op::Upload))),
    ]);
    assert!(!a.uniform_rights());
    assert!(a.sandboxed(Path::new("drop")));
    assert!(a.sandboxed(Path::new("drop/x.html")));
    // Where only signed-in callers act, they all hold the same.
    assert!(!a.sandboxed(Path::new("elsewhere")));
}

#[test]
fn sandboxed_when_the_uploader_holds_everything_here_but_not_elsewhere() {
    // `/inbox` gives anyone all five operations, but a signed-in user who opens a page planted
    // there holds `all` at the root too, where the anonymous uploader holds only `read`.
    let a = Access::from_rules(vec![
        rule(
            "",
            Grants {
                anyone: Ops::READ,
                users: Ops::ALL,
                names: vec![],
            },
        ),
        rule("inbox", Grants::anyone(Ops::ALL)),
    ]);
    assert!(a.sandboxed(Path::new("inbox")));
    assert!(a.sandboxed(Path::new("inbox/evil.html")));
    assert!(!a.sandboxed(Path::new("pub/p.txt")));
    // Without anything to gain: nobody else holds more than the anonymous caller.
    let b = Access::from_rules(vec![
        rule("", Grants::anyone(Ops::READ)),
        rule("inbox", Grants::anyone(Ops::ALL)),
    ]);
    assert!(!b.sandboxed(Path::new("inbox")));
}

#[test]
fn sandboxed_looks_at_the_closest_rule() {
    let a = standard_tree();
    // The root: anyone = read, alice = all. Nobody holds upload without all.
    assert!(!a.sandboxed(Path::new("")));
    assert!(!a.sandboxed(Path::new("pub/p.txt")));
    assert!(!a.sandboxed(Path::new("private/s.txt")));
    // Bob holds `all` in his folder but only `read` at the root, where alice holds `all`: a
    // page he plants runs as alice when she opens it.
    assert!(a.sandboxed(Path::new("people/bob/b.txt")));
    // The drop box: anyone = upload.
    assert!(a.sandboxed(Path::new("drop")));
    assert!(a.sandboxed(Path::new("drop/d.txt")));
    assert!(!a.sandboxed(Path::new("dropbox")));
}

#[tokio::test(start_paused = true)]
async fn failed_sign_ins_throttle_credentials_at_an_open_gate() {
    use axum::body::{Body, to_bytes};
    use axum::extract::ConnectInfo;
    use axum::http::{Request, StatusCode, header};
    use base64::Engine;
    use std::net::SocketAddr;
    use std::time::Duration;
    use tower::ServiceExt;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"a").unwrap();
    let mut config = serv::config::Config::for_root(dir.path());
    config.cache_dir = dir.path().join("cache");
    config.auth = vec!["alice:pw1".into()];
    config.anonymous = true;
    let app = serv::app(serv::state::AppState::new(config, None).unwrap());
    let request = |password: Option<&str>, peer: &str, forwarded: &str| {
        let mut request = Request::get("/a.txt")
            .extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()))
            .header("X-Forwarded-For", forwarded);
        if let Some(password) = password {
            let credentials =
                base64::engine::general_purpose::STANDARD.encode(format!("alice:{password}"));
            request = request.header(header::AUTHORIZATION, format!("Basic {credentials}"));
        }
        app.clone().oneshot(request.body(Body::empty()).unwrap())
    };
    let proxy = "127.0.0.1:8081";
    for attempt in 1..=10 {
        let res = request(Some("wrong"), proxy, "192.0.2.1").await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "attempt {attempt}");
    }
    for password in ["wrong", "pw1"] {
        // Several users behind the same transport peer share its limit.
        let res = request(Some(password), "127.0.0.1:8082", "192.0.2.2")
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(res.headers()[header::RETRY_AFTER], "1");
        let body = to_bytes(res.into_body(), 4096).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["error"], "too_many_attempts");
    }
    let other = request(Some("pw1"), "127.0.0.2:8081", "192.0.2.2")
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::OK);
    let anonymous = request(None, proxy, "192.0.2.1").await.unwrap();
    assert_eq!(anonymous.status(), StatusCode::OK);

    tokio::time::advance(Duration::from_millis(999)).await;
    let almost = request(Some("pw1"), proxy, "192.0.2.1").await.unwrap();
    assert_eq!(almost.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(almost.headers()[header::RETRY_AFTER], "1");
    tokio::time::advance(Duration::from_millis(1)).await;
    let accepted = request(Some("pw1"), proxy, "192.0.2.1").await.unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);
    for _ in 0..10 {
        assert_eq!(
            request(Some("wrong"), proxy, "192.0.2.1")
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
}

#[tokio::test]
async fn argon2id_user_signs_in() {
    use argon2::PasswordHasher;
    let hash = argon2::Argon2::default()
        .hash_password_with_salt(b"a-pw", b"known-test-salt!")
        .unwrap();
    let server = common::spawn(|c| c.auth = vec![format!("alice:{hash}")]).await;
    server.write("argon2.txt", b"ok");
    for (name, password, status) in [
        ("alice", "a-pw", 200),
        ("alice", "wrong", 401),
        ("unknown", "a-pw", 401),
    ] {
        let response = server
            .client
            .get(server.at("/argon2.txt"))
            .basic_auth(name, Some(password))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status);
    }
}
