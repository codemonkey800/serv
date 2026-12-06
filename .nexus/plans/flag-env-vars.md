# An env var for every flag

Plan for [#32](https://github.com/codemonkey800/serv/issues/32). Branch `feat/flag-env-vars`, base `main`.

## Goal

Every setting in `src/cli.rs` can be given as a `SERV_*` environment variable, so serv can be
configured in Docker or systemd without a long command line. Today only `SERV_USERNAME`,
`SERV_PASSWORD` and `SERV_CACHE_DIR` exist. The variables go through clap's `env`, show up in
`--help`, and are documented in the README. Flags still win over variables.

## Decisions

No questions were asked. Each open point takes the conventional choice, recorded here.

### D1. Naming: `SERV_` + the clap arg id, upper-cased

- The arg id is the struct field name in `Cli`, which is the long flag name with `-` as `_`.
  `--follow-external-symlinks` is `SERV_FOLLOW_EXTERNAL_SYMLINKS`.
- It matches the three variables that already exist, and miniserve (`MINISERVE_*`) and dufs
  (`DUFS_*`), which the issue cites.
- Negative flags keep their name: `--no-thumbs` is `SERV_NO_THUMBS=true`. No positive twins
  like `SERV_THUMBS=false`, so one flag has exactly one variable.
- Short-only flags use the field name: `-d` is `SERV_SHOW_DIR`, `-i` is `SERV_INDEX`, `-o` is
  `SERV_OPEN`, `-c` is `SERV_CACHE`.
- The positional folder gets `SERV_PATH`, like `MINISERVE_PATH`, so a container needs no
  arguments at all.
- Aliases get nothing: `--tls` and `--ssl` share `SERV_TLS`.
- `--help` and `--version` get no variable. They are actions, not settings.
- A test enforces the rule for every arg, so a flag added later without its variable fails CI.

The full list (34 variables, 3 of them existing):

| Arg | Variable | Kind |
| --- | --- | --- |
| `[path]` | `SERV_PATH` | value |
| `-p`, `--port` | `SERV_PORT` | value |
| `-a`, `--address` | `SERV_ADDRESS` | value |
| `-d` | `SERV_SHOW_DIR` | boolean value |
| `-i` | `SERV_INDEX` | boolean value |
| `-g`, `--gzip` | `SERV_GZIP` | switch |
| `-b`, `--brotli` | `SERV_BROTLI` | switch |
| `--no-compress` | `SERV_NO_COMPRESS` | switch |
| `-e`, `--ext` | `SERV_EXT` | value |
| `-s`, `--silent` | `SERV_SILENT` | switch |
| `--cors[=HEADERS]` | `SERV_CORS` | optional value |
| `-o[=PATH]` | `SERV_OPEN` | optional value |
| `-c` | `SERV_CACHE` | value |
| `-U`, `--utc` | `SERV_UTC` | switch |
| `--log-ip` | `SERV_LOG_IP` | switch |
| `-P`, `--proxy` | `SERV_PROXY` | value |
| `--spa[=FILE]` | `SERV_SPA` | optional value |
| `--username` | `SERV_USERNAME` (exists) | value |
| `--password` | `SERV_PASSWORD` (exists) | value |
| `-S`, `--tls`, `--ssl` | `SERV_TLS` | switch |
| `-C`, `--cert` | `SERV_CERT` | value |
| `-K`, `--key` | `SERV_KEY` | value |
| `-r`, `--robots[=TXT]` | `SERV_ROBOTS` | optional value |
| `--no-dotfiles` | `SERV_NO_DOTFILES` | switch |
| `--mimetypes` | `SERV_MIMETYPES` | value |
| `--live-reload` | `SERV_LIVE_RELOAD` | switch |
| `--write` | `SERV_WRITE` | switch |
| `--webdav` | `SERV_WEBDAV` | switch |
| `--unsafe-open-write` | `SERV_UNSAFE_OPEN_WRITE` | switch |
| `--max-upload` | `SERV_MAX_UPLOAD` | value |
| `--follow-external-symlinks` | `SERV_FOLLOW_EXTERNAL_SYMLINKS` | switch |
| `--cache-dir` | `SERV_CACHE_DIR` (exists) | value |
| `--no-thumbs` | `SERV_NO_THUMBS` | switch |
| `--no-qr` | `SERV_NO_QR` | switch |

Names already taken by build and dev tooling, which no flag may use: `SERV_SKIP_WEB_BUILD`,
`SERV_WEB_PREBUILT`, `SERV_CRATE_ALLOW_DIRTY`, `SERV_URL`. None collides today.

### D2. One explicit `env = "SERV_…"` per arg

- Written out on each `#[arg]`, not generated from the id. It is greppable, it is what the
  issue asks for, and it needs no extra clap feature (generated names would need `string`).
- It is the easiest shape to rebase over: #11 and #25 add one attribute to each new flag, and
  the naming test tells them if they forget.

### D3. How values map

| Kind | Variable value | Example |
| --- | --- | --- |
| Value flag | The value, as written after the flag. | `SERV_PORT=3000` |
| Switch | A boolean. `true` turns it on; `false` is the same as leaving it unset. | `SERV_WRITE=1` |
| Boolean value (`-d`, `-i`) | A boolean. | `SERV_SHOW_DIR=false` |
| Optional value | A boolean, or the value. `true` is the bare flag. | `SERV_SPA=true`, `SERV_SPA=app.html` |
| Repeatable (none yet) | One variable, values separated by commas. | `SERV_AUTH=a:1,b:2` |

- **Booleans accept `true`/`false`, `1`/`0`, `yes`/`no`, `on`/`off`, `y`/`n`, `t`/`f`, in any
  case.** This is clap's `BoolishValueParser`. Clap's default accepts only `true`/`false`, and
  `SERV_WRITE=1` would be an error. The repo's own build variables are set as `=1`, so `1` has
  to work. Anything else is a startup error, not a silent `true`.
- **Optional-value flags read a boolean or a value.** With plain clap, `SERV_SPA=true` would
  serve a file named `true`, and the only way to write a bare `--cors` would be an empty
  `SERV_CORS=`. So `true` means the bare flag, `false` means off, and anything else is the
  value. It also fits #14 to #16 (`--allow-upload[=DIR]`, `--anonymous[=DIR]`) and the shape a
  config file will want (`spa = true` or `spa = "app.html"`).
  - The rule is applied to the value, not to where it came from, so `--spa=true` on the command
    line now also means a bare `--spa`. Accepted: a SPA file, CORS header, open path or
    robots body literally named `true` or `on` is not a real use, and one rule for both
    sources is simpler than tracking the source.
- **Repeatable flags: one variable, comma-separated, via clap's `value_delimiter = ','`.**
  No flag is repeatable today (`--cors` already takes one comma-separated value). If the flag
  is given at all on the command line, the variable is ignored; the two lists do not merge.
  That is clap's behaviour and matches "flags win". A value that contains a comma can't go
  through the variable. This is guidance for #11's `--auth`: a password with a comma needs
  the flag, `--auth-file` or the config file.
- **An empty variable counts as unset.** `SERV_PORT=` would otherwise be a parse error, and
  `SERV_CORS=` would turn CORS on. Compose files and systemd units produce empty values
  easily (`${PORT:-}`), and `build.rs` already treats an empty `SERV_SKIP_WEB_BUILD` as off.
  - This changes the three existing variables in one way: `SERV_USERNAME=` and
    `SERV_PASSWORD=` are now unset, not empty credentials. An empty password with a username
    then fails the existing "`--password` is missing" check, which is the safer result.

### D4. Precedence: flag, then variable, then default

- This is what clap does; nothing is built for it. Clap records where each value came from
  (`ArgMatches::value_source`: `CommandLine`, `EnvVariable`, `DefaultValue`).
- Room for #33: the config file goes between the variable and the default. Defaults stay as
  clap `default_value`s, so #33 can fill a key only where the source is `DefaultValue` or the
  value is absent. `Cli::try_parse_from` goes through `ArgMatches` after this change (D5),
  which is where #33 will read the sources. Nothing else is added for #33 now.

### D5. One small hook in `cli.rs` for the rules that apply to every arg

- An inherent `Cli::command()` wraps the derived command with `mut_args(env_rules)`, and
  `Cli::try_parse_from` parses through it. `parse` and `try_parse_from` are already shadowed
  the same way for `-o /path`, so this follows the file's existing pattern.
- `env_rules` does three things: an empty variable is dropped (D3), switches get the boolish
  parser, and `--help` shows names without current values.
- Why a hook and not attributes: clap has no setting for "empty is unset" or a command-wide
  "hide env values", and repeating `value_parser = …, hide_env_values = true` on 30 args is
  noise that every later flag would have to copy. With the hook a new flag needs only
  `env = "SERV_…"`.
- `-d` and `-i` take a value (`ArgAction::Set`), so the hook can't spot them. They name
  `value_parser = BoolishValueParser::new()` themselves.
- All of this was tried against clap 4.6.10 in a throwaway crate before writing the plan.

### D6. `--help` shows the names, never the values

- Clap prints `[env: SERV_PORT=3000]` by default, with the current value. That would print a
  proxy URL or anything else in the environment, and it makes help output depend on the
  environment. With `hide_env_values` on every arg it prints `[env: SERV_PORT]`.
- Known wart, accepted: a variable that is set but empty is dropped by the hook before help
  is drawn, so that one run's `--help` doesn't list it.

### D7. No Cargo changes

- `clap` already has the `env` feature (`features = ["derive", "env", "wrap_help"]`).
  `BoolishValueParser`, `Resettable`, `Command::mut_args` and `FromArgMatches` need no
  feature. `Cargo.toml` and `Cargo.lock` stay untouched, so `--locked` keeps passing.
- If a task finds it needs a new feature or crate, that is a deviation: stop and say so.

### D8. Out of scope

- Error text still names the flag (`invalid value 'x' for '--port <PORT>'`, "`--password` is
  missing"), also when the value came from a variable. That is clap's wording.
- `-d`'s help still says `[possible values: true, false]` though it accepts more.
- No Docker image, no systemd unit file, no config file (#33).
- `RUST_LOG` and the build variables are unchanged.

## Notes for the tasks

- Work only in this worktree. One commit per task, with the subject given. Stage only the
  files the task lists.
- Run all three checks before each commit:
  - `cargo fmt --check`
  - `SERV_SKIP_WEB_BUILD=1 cargo clippy --locked --all-targets -- -D warnings`
  - `SERV_SKIP_WEB_BUILD=1 cargo test --locked --no-fail-fast -- --skip html_change_sends_reload`
    (CI runs the tests with a prebuilt UI instead of the skip variable; locally the skip is
    fine and much faster.)
- Keep the diff in the `Cli` struct to attribute edits. Don't reorder fields, rename them or
  reflow doc comments: #11 and #25 add flags in parallel and rebase onto this.
- Sketch of the hook, verified on clap 4.6.10. Adapt the names and comments, keep the shape:

  ```rust
  use clap::builder::{BoolishValueParser, Resettable};
  use clap::{Arg, ArgAction, Command, CommandFactory, FromArgMatches, Parser};

  impl Cli {
      /// The clap command with the env var rules applied. Shadows [`CommandFactory::command`].
      pub fn command() -> Command {
          <Cli as CommandFactory>::command().mut_args(env_rules)
      }

      pub fn try_parse_from<I, T>(args: I) -> Result<Cli, clap::Error> /* same bounds */ {
          let args = join_open_path(args.into_iter().map(Into::into).collect());
          let mut matches = Cli::command().try_get_matches_from(args)?;
          <Cli as FromArgMatches>::from_arg_matches_mut(&mut matches)
              .map_err(|e| e.format(&mut Cli::command()))
      }
  }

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
      if empty { arg.env(Resettable::Reset) } else { arg }
  }
  ```

  `join_open_path` already calls `Cli::command()`; with the inherent method it picks up the
  hooked command, which is fine.

## Tasks

### 1. Add a `SERV_*` variable to every arg

- **Commit:** `feat(cli): add a SERV_* env var for every flag`
- **Depends on:** nothing
- **Files:** `src/cli.rs`, `tests/cli.rs`

In `src/cli.rs`:

1. Add `env = "SERV_<ID>"` to every arg in `Cli` that lacks one, using the table in D1. That
   includes the positional `path`. Leave `version` alone.
2. Add `value_parser = BoolishValueParser::new()` to `show_dir` and `index`.
3. Add the inherent `Cli::command()` and `env_rules`, and route `Cli::try_parse_from` through
   them, as in the sketch. Keep the existing `hide_env_values = true` on `password`.
4. Update the module doc comment to say every flag has a `SERV_*` variable and state the
   naming rule in one line, so the next person adding a flag sees it.

In `tests/cli.rs`:

1. Replace the hard-coded `ENV_VARS` list. `try_parse_env` clears every variable the command
   declares (`Cli::command().get_arguments().filter_map(|a| a.get_env())`), so the list can't
   go stale. Collect the names before taking them out of the environment, all under `ENV`.
2. `binary_prints_version` spawns the binary and inherits the process environment. Make it
   hold `lock()` while it runs, so a variable another test set can't leak into it.
3. Add tests (all through `try_parse_env`, so they hold the lock):
   - **Naming rule.** Every arg except `version` and `help` has
     `get_env() == "SERV_" + id.to_uppercase()`. The failure message names the arg.
   - **Each kind reads its variable.** At least: `SERV_PORT`, `SERV_ADDRESS`, `SERV_EXT`,
     `SERV_CACHE=-1`, `SERV_PROXY`, `SERV_CERT`/`SERV_KEY`, `SERV_MIMETYPES`,
     `SERV_MAX_UPLOAD`, `SERV_PATH`, and every switch set to `true`.
   - **Booleans.** For one switch and for `SERV_SHOW_DIR`: each of `true`, `1`, `yes`, `on`,
     `TRUE` is on; each of `false`, `0`, `no`, `off` is off; `maybe` is an error.
     `SERV_NO_THUMBS=true` gives `thumbs == false`.
   - **Flags win.** A value flag (`-p 2` over `SERV_PORT=1`), a switch (`--write` over
     `SERV_WRITE=false`), a boolean value (`-d true` over `SERV_SHOW_DIR=false`), the
     positional (`dist` over `SERV_PATH=/srv`). Keep the existing `--username` case.
   - **Empty is unset.** With `SERV_PORT`, `SERV_GZIP`, `SERV_CORS`, `SERV_SPA`,
     `SERV_SHOW_DIR`, `SERV_PATH` and `SERV_USERNAME` all set to `""`, the result equals
     `parse(&[])` on those fields.
   - **Invalid values fail.** `SERV_PORT=abc` is an error.
   - **Help.** With `SERV_PASSWORD=hunter2` and `SERV_PROXY=http://secret.test` set, the text
     of the `--help` error (`e.render().to_string()`) contains `[env: NAME]` for every
     declared variable, and contains neither `hunter2` nor `secret.test`. Take the names from
     `Cli::command()`, not a list. Help wraps at 100 columns and can break between `[env:`
     and the name, so collapse runs of whitespace to one space before matching.

Existing tests must pass unchanged, apart from the helper edits above.

### 2. Optional-value flags read a boolean or a value

- **Commit:** `feat(cli): read true and false for optional-value flags`
- **Depends on:** 1
- **Files:** `src/cli.rs`, `src/config.rs`, `tests/cli.rs`

Applies D3's rule to `cors`, `open`, `spa` and `robots`.

1. `src/cli.rs`: set `default_missing_value = "true"` on those four, so the bare flag is
   shorthand for `=true`. Nothing else in the file changes.
2. `src/config.rs`: add a private helper, and use it in `Config::from_args` for the four
   fields. The bare values move here and live only here: `""` for `cors` (applied before the
   existing comma split, so bare CORS is still `Some(vec![])`), `"/"` for `open`,
   `"index.html"` for `spa`, `DEFAULT_ROBOTS` for `robots`.

   ```rust
   /// A flag with an optional value also reads a boolean: `true` is the bare flag and `false`
   /// is off. Anything else is the value. So `SERV_SPA=true` works like `--spa`.
   fn optional_value(value: Option<String>, bare: &str) -> Option<String> {
       match value.as_deref().and_then(boolish) {
           Some(true) => Some(bare.to_string()),
           Some(false) => None,
           None => value,
       }
   }
   ```

   `boolish(&str) -> Option<bool>` is a small private function with the same words as clap's
   parser, case-insensitive: `y yes t true on 1` and `n no f false off 0`.
3. `tests/cli.rs`:
   - **Bare equals `true`, generically.** For every arg whose action takes values and whose
     `num_args` minimum is 0, parsing the bare flag and parsing nothing with its variable set
     to `true` give the same `Config` (compare the `Debug` output). Use the long flag, or
     the short one when there is none (`-o`). Derive the list from `Cli::command()`, so #14
     to #16 are covered when they land.
   - **Per flag.** `SERV_CORS=true` is `Some(vec![])`; `SERV_CORS=X-Foo, X-Bar` gives both
     headers; `SERV_SPA=app.html`; `SERV_OPEN=/docs/`; `SERV_ROBOTS=true` is
     `DEFAULT_ROBOTS`; a custom `SERV_ROBOTS` body passes through.
   - **`false` is off**, for all four, and so is `--spa=false`.
   - **Same words as switches.** Every word in the boolish list gives the same on or off for
     `SERV_GZIP` and for `SERV_SPA`, so the two lists can't drift.
   - The existing `optional_values_never_swallow_the_root`, `open`,
     `open_space_form_takes_a_slash_path`, `cors`, `proxy_and_spa` and `robots` tests pass
     unchanged. They assert on `Config`, which is why the `Cli` field values may change.

### 3. Document the variables

- **Commit:** `docs: document the SERV_* env vars`
- **Depends on:** 1, 2
- **Files:** `README.md`, `CONTRIBUTING.md`, `docs/architecture.md`

1. `README.md`, flag reference:
   - Add a third column, `Variable`, to the flag table and fill it for every row from D1.
     `-v` and `-h` get an empty cell. Drop the three "Also `SERV_…`" notes, which the column
     replaces.
   - Under the table, still inside the `<details>` block, add a short "Environment
     variables" part with:
     - the naming rule in one sentence;
     - the value table from D3 (value, switch, optional value), the list of boolean words,
       and "an empty variable counts as unset";
     - precedence: a flag beats its variable, and a variable beats the default;
     - a note that `--help` lists every variable;
     - one example each for a shell one-liner and a systemd `Environment=` block, using
       `SERV_PORT`, `SERV_WRITE=1`, `SERV_USERNAME`, `SERV_PASSWORD` and `SERV_PATH`. No
       `docker run` example: serv ships no image.
   - Don't describe repeatable flags in the README yet; none exists.
2. `README.md`, elsewhere: in "More examples" or the write mode section, show the password
   coming from `SERV_PASSWORD` once, since a variable keeps it out of the process list.
   One line; skip it if the section already says so.
3. `CONTRIBUTING.md`, "Project conventions": extend "Document every flag" to say each new
   flag takes `env = "SERV_<FLAG_NAME>"`, that a test enforces it, and that repeatable flags
   use `value_delimiter = ','`. List the four reserved build and dev names from D1.
4. `docs/architecture.md`: in the project layout, `cli.rs, config.rs` becomes "CLI flags,
   their env vars and validated config".
5. Follow the README's existing voice: short sentences, tables for anything with rows.
   `docs/api.md` and `docs/access-control.md` need no change.

Run the checks anyway; `tests/` has tests that read repo files.

## Done means

- Every arg in `Cli` except `version` has a `SERV_*` variable named by D1, and a test fails
  if one is missing or misnamed.
- `serv --help` prints `[env: SERV_…]` for each, without values.
- Flags beat variables for every kind; empty variables are ignored; bad values stop serv
  with clap's error.
- README, CONTRIBUTING and the architecture doc describe it.
- `Cargo.toml` and `Cargo.lock` are unchanged, and the three checks pass.

## Handoff

- `/.nexus` is in `.gitignore` on `main` (`3f7fd33 chore: ignore .nexus entirely`). This file
  was committed with `git add -f` because the plan step was told to commit it. Remove it
  from the branch (`git rm --cached` or a revert) before the PR is squash-merged, or it
  lands on `main`.
