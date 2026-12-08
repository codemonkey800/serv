use serv::access::{Access, Caller, Op, Ops, User, UserError, Users, check_name};

fn user(name: &str, password: &str) -> User {
    User {
        name: name.into(),
        password: password.into(),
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
    assert_eq!(names, ["read", "upload", "mkdir", "rename", "delete"]);
    assert_eq!(Op::Mkdir.to_string(), "mkdir");
    assert_eq!(Op::WRITE, [Op::Upload, Op::Mkdir, Op::Rename, Op::Delete]);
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
        serde_json::json!(["read", "upload", "mkdir", "rename", "delete"])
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

#[test]
fn access_no_flags_no_users() {
    let a = Access::from_flags(Ops::NONE, false);
    assert_eq!(a.ops(&Caller::Anonymous), Ops::READ);
    assert!(!a.any_write());
    assert!(!a.open_write());
}

#[test]
fn access_all_flags_no_users() {
    let a = Access::from_flags(Ops::WRITE, false);
    assert_eq!(a.ops(&Caller::Anonymous), Ops::ALL);
    assert_eq!(a.ops(&alice()), Ops::ALL);
    assert!(a.any_write());
    assert!(a.open_write());
}

#[test]
fn access_no_flags_with_users() {
    let a = Access::from_flags(Ops::NONE, true);
    assert_eq!(a.ops(&alice()), Ops::READ);
    assert_eq!(a.ops(&Caller::Anonymous), Ops::NONE);
    assert!(!a.can(&Caller::Anonymous, Op::Read));
    assert!(!a.any_write());
    assert!(!a.open_write());
}

#[test]
fn access_all_flags_with_users() {
    let a = Access::from_flags(Ops::WRITE, true);
    assert_eq!(a.ops(&alice()), Ops::ALL);
    assert_eq!(a.ops(&Caller::Anonymous), Ops::NONE);
    assert!(a.any_write());
    assert!(!a.open_write());
}

#[test]
fn access_upload_only() {
    let a = Access::from_flags(Ops::of(Op::Upload), false);
    let c = Caller::Anonymous;
    assert!(a.can(&c, Op::Read));
    assert!(a.can(&c, Op::Upload));
    assert!(!a.can(&c, Op::Mkdir));
    assert!(!a.can(&c, Op::Rename));
    assert!(!a.can(&c, Op::Delete));
    assert!(a.any_write());
    assert!(a.open_write());
}

#[test]
fn caller_of_extensions() {
    let mut ext = axum::http::Extensions::new();
    assert_eq!(Caller::of(&ext), Caller::Anonymous);
    ext.insert(alice());
    assert_eq!(Caller::of(&ext), alice());
}
