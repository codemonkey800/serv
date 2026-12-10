//! `serv --hash-password`: prints the hash of a password for use in `--auth`, `--password` or the
//! config file, so the password itself never sits on a command line or in a file.
//!
//! The password comes from the terminal (asked twice, without echo) or, when stdin is not a
//! terminal, from stdin read to its end (not hidden). It is never an argument, because an argument shows up in `ps` and the shell history.

use std::io::{IsTerminal, Read, Write};

use anyhow::{Context, Result, bail};

use crate::access::Scheme;

/// Reads a password and prints its hash and a newline on stdout.
pub fn run(scheme: Scheme) -> Result<()> {
    let stdin = std::io::stdin();
    let password = if stdin.is_terminal() {
        let first = rpassword::prompt_password("Password: ").context("cannot read the password")?;
        let second =
            rpassword::prompt_password("Repeat password: ").context("cannot read the password")?;
        if first != second {
            bail!("the passwords don't match");
        }
        check_chars(&first)?;
        first
    } else {
        read_piped(stdin.lock())?
    };
    if password.is_empty() {
        bail!("no password given");
    }
    // `println!` would panic on a full or closed stdout.
    writeln!(
        std::io::stdout().lock(),
        "{}",
        scheme.hash(password.as_bytes())
    )
    .context("cannot write the hash")?;
    Ok(())
}

/// Refuses control characters (tab, escape, ...). The terminal prompt drops them silently, so
/// both paths refuse them and give the same hash for the same input.
fn check_chars(password: &str) -> Result<()> {
    if password.chars().any(char::is_control) {
        bail!("the password cannot contain control characters, such as a tab");
    }
    Ok(())
}

/// Reads all of `input` as one password: one trailing `\n` or `\r\n` is dropped, and any other
/// line break is an error, so a half-hashed file can't print a hash that looks fine.
fn read_piped(mut input: impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    input
        .read_to_end(&mut bytes)
        .context("cannot read the password from stdin")?;
    let mut text = String::from_utf8(bytes).context("the password is not valid UTF-8")?;
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    if text.contains('\n') || text.contains('\r') {
        bail!("the password must be a single line");
    }
    check_chars(&text)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::{check_chars, read_piped};

    fn read(input: &str) -> anyhow::Result<String> {
        read_piped(input.as_bytes())
    }

    #[test]
    fn strips_one_trailing_line_ending() {
        assert_eq!(read("hunter2").unwrap(), "hunter2");
        assert_eq!(read("hunter2\n").unwrap(), "hunter2");
        assert_eq!(read("hunter2\r\n").unwrap(), "hunter2");
    }

    #[test]
    fn empty_input_is_an_empty_password() {
        assert_eq!(read("").unwrap(), "");
        assert_eq!(read("\n").unwrap(), "");
    }

    #[test]
    fn more_than_one_line_is_an_error() {
        let e = read("one\ntwo\n").unwrap_err();
        assert!(e.to_string().contains("single line"), "{e}");
        read("one\r\ntwo").unwrap_err();
        read("one\n\n").unwrap_err();
    }

    #[test]
    fn inner_spaces_are_kept() {
        assert_eq!(read("  a b  c \n").unwrap(), "  a b  c ");
    }

    #[test]
    fn invalid_utf8_is_an_error() {
        read_piped(&[0xff, 0xfe][..]).unwrap_err();
    }

    #[test]
    fn piped_control_characters_are_refused() {
        for bad in ["a\tb\n", "a\u{1b}[0m", "a\u{7f}", "a\0b"] {
            let e = read(bad).unwrap_err();
            assert!(e.to_string().contains("control"), "{bad:?}: {e}");
        }
        assert_eq!(read("p@ss w0rd ünï\n").unwrap(), "p@ss w0rd ünï");
    }

    #[test]
    fn control_characters_are_refused() {
        for bad in ["a\tb", "a\u{1b}[0m", "a\u{7f}", "a\0b"] {
            let e = check_chars(bad).unwrap_err();
            assert!(e.to_string().contains("control"), "{bad:?}: {e}");
        }
        check_chars("p@ss w0rd ünï").unwrap();
    }

    #[test]
    fn a_lone_carriage_return_is_not_a_line_ending() {
        read("abc\r").unwrap_err();
        read("a\rb").unwrap_err();
    }
}
