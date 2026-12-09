//! `serv --hash-password`: prints the hash of a password for use in `--auth`, `--password` or the
//! config file, so the password itself never sits on a command line or in a file.
//!
//! The password comes from the terminal (asked twice, without echo) or from stdin when it is
//! piped. It is never an argument, because an argument shows up in `ps` and the shell history.

use std::io::{IsTerminal, Read};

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
        first
    } else {
        read_piped(stdin.lock())?
    };
    if password.is_empty() {
        bail!("no password given");
    }
    println!("{}", scheme.hash(password.as_bytes()));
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
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::read_piped;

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
}
