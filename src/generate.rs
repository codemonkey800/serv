//! `serv --completions SHELL` and `serv --manpage`: print a shell completion script or the man
//! page on stdout.
//!
//! The text is built from the derive's own command, not [`Cli::command`]: that one drops the `env`
//! of any variable that is set but empty, which would make a package's man page depend on the
//! machine that built it. Variable values are hidden, so a set `SERV_PASSWORD` never shows up.

use std::io::Write;

use anyhow::{Context, Result};
use clap::{Command, CommandFactory};
use clap_complete::Shell;

use crate::cli::Cli;

/// The binary name the scripts complete.
const BIN_NAME: &str = "serv";

/// The command to generate from: the same as serv's, with every environment variable name listed
/// and no value shown.
fn command() -> Command {
    <Cli as CommandFactory>::command().mut_args(|arg| arg.hide_env_values(true))
}

/// The completion script for `shell`.
pub fn completions_text(shell: Shell) -> Vec<u8> {
    let mut out = Vec::new();
    clap_complete::generate(shell, &mut command(), BIN_NAME, &mut out);
    out
}

/// The man page, in roff.
pub fn manpage_text() -> Result<Vec<u8>> {
    let mut out = Vec::new();
    // clap_mangen's synopsis doesn't mark an argument that repeats, so its name has to.
    let command = command().mut_arg("path", |arg| arg.value_name("PATH..."));
    clap_mangen::Man::new(command)
        .render(&mut out)
        .context("cannot render the man page")?;
    Ok(out)
}

/// Prints the completion script for `shell` on stdout.
pub fn completions(shell: Shell) -> Result<()> {
    write_stdout(&completions_text(shell), "the completion script")
}

/// Prints the man page on stdout.
pub fn manpage() -> Result<()> {
    write_stdout(&manpage_text()?, "the man page")
}

/// Writes all of `bytes` to stdout. The text is rendered first: the generators panic on a write
/// error, and `println!` would panic on a full or closed stdout.
fn write_stdout(bytes: &[u8], what: &str) -> Result<()> {
    let mut out = std::io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        // The reader quit early (`serv --manpage | head`); that is not an error.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        r => r.with_context(|| format!("cannot write {what}")),
    }
}
