# Multiple users (#11)

Plan for [#11 Support multiple users](https://github.com/codemonkey800/serv/issues/11).
Branch `feat/multiple-users`, base `main` at `2d2b6b5`. One PR for this issue.

## Goal

Several people can each sign in to one serv with their own login.

- A repeatable `--auth USER:PASS` flag adds a user.
- `--username` and `--password` keep working as the shorthand for one user.
- The auth layer checks the credentials against every user, in constant time.
- Each request carries a `Caller` (anonymous or a user) for later issues to use.
- The request log shows the name of the signed-in user.

This is exactly the #11 row of "Which issue builds what" in
[`docs/access-control.md`](../../docs/access-control.md). Every user has the same rights.

## Out of scope

| Left out | Built by |
| --- | --- |
| Rules, `Op`, `Access`, `can()`, per-folder or per-user rights | #14, #15, #16 |
| `--anonymous`, the sign-in URL, `user` and `signIn` on `info` | #16 |
| Hashed passwords | #12 |
| `--auth-file` | #13 |
| `private` in `Cache-Control` for signed-in requests | #16 (it comes with anonymous read) |
| Banner changes (the rule table) | #14 to #16 |
| Any change under `web/` | none needed: `info.auth` keeps its meaning |

## Context for whoever runs a task

- **Auth today.** `src/layers/mod.rs` adds a basic auth layer only when `Config.username` and
  `Config.password` are both set. It compares one stored pair with `subtle::ConstantTimeEq`
  and answers 401 `unauthorized` with `WWW-Authenticate: Basic realm="serv"`.
- **Layer order**, outermost first: request log, basic auth, CORS, compression, router. The
  log layer prints its line *before* it calls the inner layers.
- **`Config::has_auth()`** is read by `src/banner.rs`, `src/api/info.rs` (`auth` field) and
  write guard 4 in `src/api/fs.rs`.
- **Tests.** `tests/common/mod.rs` has `spawn(|c| { /* edit Config */ })`, a real server on
  `127.0.0.1:0`. `tests/layers.rs` has `spawn_layers`, which wraps a custom `Router` in
  `layers::apply`. Existing auth tests are in `tests/layers.rs`, `tests/security.rs`
  ("Basic auth" section), `tests/cli.rs` and `tests/banner.rs`. They set `c.username` and
  `c.password` directly, and **must keep passing without edits**, apart from the one
  signature change in task 4.
- **`.nexus/` is git-ignored.** Use `git add -f` for this plan file only.

## Decisions

Open choices were settled with the design's recommendation, or the conventional option when
the design is silent. None of these is waiting on an answer.

| # | Decision | Why |
| --- | --- | --- |
| 1 | `--auth` takes `USER:PASS`, split at the **first** `:`. The password may hold more colons. | Same split as the basic auth header, and the existing test `auth_password_may_contain_colons`. |
| 2 | Users come from `--username`/`--password` first (when both are set), then each `--auth` in order. The two forms can be combined. | Design: the pair is "shorthand for one `--auth`". |
| 3 | `Config` keeps `username` and `password` and gains a raw `auth: Vec<String>`. `Config::users()` builds and checks the user list. `from_args` stays infallible. | The existing suites set those two fields and must pass unchanged. It mirrors `max_upload` (raw value, accessor, `validate` rejects). |
| 4 | Username checks, at startup: not empty, no `:`, not `anyone` or `users`, not defined twice. Reserved names match exactly, so `Anyone` is allowed. | Design, "Who" and "Startup checks". Duplicates are in the same startup row and only become reachable with `--auth`. Usernames are compared byte for byte everywhere else. |
| 5 | No new password rules. `--auth alice:` defines an empty password, as `--password ""` does today. | #12 owns how a password is verified. |
| 6 | Error messages name the user, never the password. An `--auth` value with no `:` is not echoed, only its position. | The value may be a mistyped secret. |
| 7 | `Caller`, `User` and `Users` live in a new `src/access/mod.rs`. `Config` holds the raw flags and the startup checks. `AppState` gains `users: Arc<Users>`. | The design puts `Caller` in `src/access/mod.rs`. Keeping the user list and its check next to it gives #12 and #13 one place to change. `Access` replaces `AppState.users` in #14 to #16. |
| 8 | The all-users check never returns early. It compares the name and password of every user with `ct_eq`, combines the results as `subtle::Choice`, and branches once after the loop. | Design: "Every stored user is compared, in constant time". `ct_eq` on slices still reveals a length mismatch, as today. #12 removes that for passwords. |
| 9 | The auth layer is **always** installed. With no users it never reads `Authorization` and every caller is `Caller::Anonymous`. | Later issues can rely on a `Caller` in every request. Ignoring the header keeps today's behavior, which `-P` proxy setups need: their bearer tokens go to the upstream. |
| 10 | With users defined: no header gives 401, valid credentials give that user, anything else gives 401. Same body and challenge as today. | The design's "Reading the credentials" table, plus the gate. With only the `/` rule and `users = read`, `anyone` holds nothing, so the gate refuses every anonymous request. |
| 11 | The name reaches the log as the design says: the auth layer puts the `Caller` in a **response extension**, and the log layer writes its line after the inner layers return. | Design, "Where the code goes". The log layer is outermost and can't see request extensions set inside it. |
| 12 | The log line is written from a drop guard, so a request that is dropped before serv answers (client gone, handler panic) is still logged, without a name. The date in the line stays the arrival time. | Printing after the inner layers would otherwise lose those lines, which are logged today. |
| 13 | Log format: the name goes after the IP, bare: `[date] 10.0.0.2 alice "GET /a" "ua"`, or `[date] alice "GET /a" "ua"` without `--log-ip`. A request that isn't signed in gets no name and no placeholder. No new flag. | The order follows the Common Log Format (host, then user). Lines without a user stay byte-identical to today. The design lists no log flag. |
| 14 | A failed login is logged without a name. | Only a verified name is trusted. An attempted name is whatever the client sent. |
| 15 | `has_auth()` becomes "any user is defined". Write guard 4 and the open-write startup check keep using it. | Design. Guard 4 moving to "every anonymous request" is #16, and is the same thing while anonymous access doesn't exist. |
| 16 | `--auth` gets **no env var** in this PR. | #32 had not merged when this was planned (`origin/main` = `2d2b6b5`). Task 8 covers the case where it lands first. |
| 17 | `src/cli.rs` changes by one inserted field, placed after `password`. No existing line is edited. | #32 edits the `#[arg]` line of nearly every other flag. One insertion rebases cleanly. |

### Compatibility

| Change | Before | After |
| --- | --- | --- |
| `--username anyone`, `--username users` | Worked. | serv refuses to start. This is the exception the design calls out. |
| `--username ""` | Worked, with an empty name. | serv refuses to start. Same check, not named in the design. |
| `--username a:b` | Started, but nobody could sign in. | serv refuses to start. |
| Request log with a login | `[date] "GET /a" "ua"` | A signed-in request's line gains the name. Lines appear when serv answers, not when the request arrives. |

Everything else about existing commands is unchanged.

## Checks

Run all three before every commit that touches `src/` or `tests/`. They are the CI checks.

```sh
cargo fmt --check
SERV_SKIP_WEB_BUILD=1 cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --no-fail-fast -- --skip html_change_sends_reload
```

- Set `SERV_SKIP_WEB_BUILD=1` for the test run too. It only skips the Vite build.
- No task changes `web/`, so the pnpm checks don't apply. If a task does end up touching
  `web/`, also run
  `pnpm --dir web install --frozen-lockfile && pnpm --dir web run typecheck && pnpm --dir web test`.
- Docs-only commits (task 7) need no checks.
- Stage only the files the task lists. Other sessions may share the worktree.

## Tasks

```mermaid
flowchart LR
  t1["1 access module"] --> t2["2 config and state"]
  t2 --> t3["3 auth layer"]
  t3 --> t4["4 name in the log"]
  t3 --> t5["5 --auth flag"]
  t4 --> t6["6 end-to-end log test"]
  t5 --> t6
  t4 --> t7["7 docs"]
  t5 --> t7
  t6 --> t8["8 SERV_AUTH, only if issue 32 merged"]
  t7 --> t8
```

The flag is exposed in task 5, after the layer behind it works, so no commit leaves `--auth`
accepted but unchecked.

### 1. Access module: `Caller`, `User`, `Users`

- **Commit:** `feat(access): add Caller and the user list`
- **Depends on:** nothing
- **Files:** `src/access/mod.rs` (new), `src/lib.rs` (`pub mod access;`), `tests/access.rs` (new)
- **Checks:** fmt, clippy, test

Build:

- `pub enum Caller { Anonymous, User(Arc<str>) }` with `Debug, Clone, PartialEq, Eq` and
  `name(&self) -> Option<&str>`.
- `pub const RESERVED_NAMES: [&str; 2] = ["anyone", "users"];`
- `pub struct User { pub name: String, pub password: String }`. Write `Debug` by hand so it
  never prints the password.
- `User::parse(spec: &str) -> Result<User, UserError>`: split at the first `:`. No `:` is an
  error.
- `pub fn check_name(name: &str) -> Result<(), UserError>`: empty, contains `:`, reserved.
- `pub struct Users`: `Users::new(Vec<User>) -> Result<Users, UserError>` runs `check_name`
  on each and refuses a name defined twice. Also `is_empty()`, `len()`, `names()`.
- `Users::verify(&self, name: &[u8], password: &[u8]) -> Option<Caller>`: decision 8. No
  early return, one branch after the loop. Empty list returns `None`.
- `UserError` is a `thiserror` enum (`MissingColon`, `EmptyName`, `ColonInName(String)`,
  `Reserved(String)`, `Duplicate(String)`). Its messages follow decision 6.
- Module doc: say that rules (`Op`, `Rule`, `Access`) arrive with #14 to #16.

Test in `tests/access.rs`:

- `parse`: `a:b`, `a:b:c` (password `b:c`), `a:` (empty password), `:b` parses to an empty
  name that `Users::new` then refuses, `alice` is `MissingColon`.
- `check_name`: empty, `a:b`, `anyone`, `users` fail. `Anyone`, `user`, `a b` pass.
- `Users::new`: a duplicate fails and the message names the user.
- `verify`: each of three users signs in. Wrong password, another user's password, unknown
  name, a name that is a prefix of a real one, and an empty list all give `None`.
- `Debug` of a `User` and of `Users` does not contain the password.

### 2. Config and state: the user list and its startup checks

- **Commit:** `feat(config): build and check the user list`
- **Depends on:** 1
- **Files:** `src/config.rs`, `src/state.rs`, `tests/cli.rs`
- **Checks:** fmt, clippy, test

Build:

- `Config` gains `pub auth: Vec<String>`, documented as the raw `--auth` values. Set it to
  `Vec::new()` in both `from_args` and `for_root` for now. Task 5 wires the flag.
- `Config::users(&self) -> Result<Users>`: decision 2. Use the `username`/`password` pair
  only when both are set. Add context so an error says where the name came from
  (`--username`, or `--auth` value N, counted from 1).
- `validate()` calls `self.users()?` right after the existing half-auth `match`. Leave that
  `match` as it is.
- `AppState` gains `pub users: Arc<Users>`, built in `AppState::new` from `config.users()?`.
- **Don't change `has_auth()` or the layer here.** Task 3 switches both in one commit.

Test in `tests/cli.rs`, next to the other `validate_*` tests, by setting `c.auth` directly:

- Two users validate, and `users()` returns the shorthand user first, then `--auth` order.
- Each of these fails with a message that names the problem: `a:1` twice, `c.username = a`
  plus `--auth a:2`, `:pw`, `alice` (and the message does not contain `alice`), `anyone:pw`,
  `users:pw`, `c.username = "anyone"`, `c.username = ""`, `c.username = "a:b"`.
- `Anyone:pw` and `a:` validate.
- `validate_half_auth` still passes unchanged.

### 3. Auth layer: check every user, attach the `Caller`

- **Commit:** `feat(auth): check every user and attach the caller`
- **Depends on:** 2
- **Files:** `src/layers/mod.rs`, `src/config.rs`, `src/api/fs.rs`, `tests/layers.rs`,
  `tests/security.rs`, `tests/cli.rs`
- **Checks:** fmt, clippy, test

Build:

- Replace the `Credentials` struct with a function that reads the header and asks
  `Users::verify`: decisions 9 and 10. Keep the header parsing rules (scheme compared
  case-insensitively, standard base64, split at the first `:`).
- Install the layer always. On success, insert the `Caller` into the request extensions,
  run the inner layers, then insert the same `Caller` into the response extensions.
- A 401 gets no `Caller` in its response extensions.
- `has_auth()` becomes "any user is defined": the pair is set, or `auth` is not empty. It
  must stay cheap and infallible, because guard 4 calls it on every write.
- Messages: the open-write error in `validate()` says to add a login with `--auth USER:PASS`
  or `--username` and `--password`. It must still contain `--username`, `--password` and
  `--unsafe-open-write`, which `validate_open_write` asserts. The guard 4 message in
  `src/api/fs.rs` becomes "writes without a login need an IP address or localhost in the
  URL".
- Update the module doc and the `guard` doc comment where they describe auth.

Test:

- `tests/layers.rs`: with `c.auth = [alice:pw1, bob:pw:2]` plus a `username`/`password`
  user, all three sign in. Alice's name with Bob's password, an unknown user and no header
  get 401 with the challenge.
- `tests/layers.rs`: with no users, a request with `Authorization: Bearer x` and one with
  wrong basic credentials both get 200.
- `tests/layers.rs`, in process with `tower::ServiceExt::oneshot` on the layered router
  (`for_root` is silent, so the log layer is absent): a route that returns its
  `Extension<Caller>` sees the signed-in name, and sees `Anonymous` when no users are
  defined. The response extensions hold the same `Caller`, and a 401 holds none.
- `tests/security.rs`, "Basic auth" section: a two-user fixture where crossed credentials,
  a name plus `:` plus password packed into the name half, `anyone` and `users` as login
  names, and an empty name all get 401 on a file, an API route and a write route. Each real
  user passes. A write through a hostname `Host` passes for a user defined only by
  `c.auth`.
- `tests/cli.rs`: `has_auth()` is true with only `c.auth` set, and `validate_open_write`
  style: `--write` on `0.0.0.0` validates with only `c.auth` set.
- `basic_auth_protects_every_route`, `auth_password_may_contain_colons` and
  `basic_auth_guards_every_route` pass unchanged.

### 4. The name in the request log

- **Commit:** `feat(log): show the signed-in user in the request log`
- **Depends on:** 3
- **Files:** `src/layers/mod.rs`, `tests/layers.rs`
- **Checks:** fmt, clippy, test

Build:

- `log_line` gains `user: Option<&str>` after `ip`: decision 13.
- The log layer reads the date, IP, method, path and user agent before it runs the inner
  layers, as today. It holds them in a guard that writes the line when dropped: decision
  12. After the inner layers return, it copies the name from the response's `Caller`
  extension into the guard.
- In the guard's `Drop`, write with `writeln!` to stdout and ignore the error. `println!`
  panics on a closed stdout, and a panic while unwinding aborts the process.
- Update the module doc: the line is written when serv answers.

Test in `tests/layers.rs`:

- `log_line_format`: add `None` to the two existing calls (the one allowed edit to an
  existing test). Add cases with a name, with and without an IP.

### 5. The `--auth` flag

- **Commit:** `feat(cli): add a repeatable --auth flag`
- **Depends on:** 3
- **Files:** `src/cli.rs`, `src/config.rs`, `tests/cli.rs`
- **Checks:** fmt, clippy, test

Build:

- `src/cli.rs`: insert one field directly after `password`: decision 17.

  ```rust
  /// Add a basic auth user as `USER:PASS`. Repeat it for more users.
  ///
  /// `--username` and `--password` are shorthand for one more.
  #[arg(long, value_name = "USER:PASS")]
  pub auth: Vec<String>,
  ```

  A `Vec<String>` option is repeatable in clap's derive, one value per use. Touch nothing
  else in the file. `join_open_path` needs no change: `takes_next` already covers it.
- `src/config.rs`: `from_args` sets `auth: cli.auth`.

Test in `tests/cli.rs`:

- `defaults`: `auth` is empty.
- `--auth a:1 --auth b:2` and `--auth=a:1` parse, in order. With `--username u --password p`
  too, `users()` gives `u`, `a`, `b`.
- `--auth a:1 -o /docs/` still joins the open path, and `--auth` with no value is a clap
  error.
- The binary (`env!("CARGO_BIN_EXE_serv")`, as `binary_prints_version` does) exits non-zero
  for `--auth anyone:pw <root>` and for `--username users --password p <root>`, and stderr
  names the reserved name. Remove `SERV_USERNAME` and `SERV_PASSWORD` from the child's
  environment. This pins the compatibility exception.
- `--help` output contains `--auth <USER:PASS>`.

### 6. End-to-end test: flag to log line

- **Commit:** `test(auth): cover --auth from the flag to the request log`
- **Depends on:** 4, 5
- **Files:** `tests/layers.rs`
- **Checks:** fmt, clippy, test

The log goes to stdout, which no in-process test can read, so run the binary.

- Start `serv -a 127.0.0.1 -p 0 --no-qr --auth alice:pw1 --auth bob:pw2 <temp root>` with
  stdout piped. Remove `SERV_USERNAME` and `SERV_PASSWORD` from its environment.
- Read stdout on a thread into a channel. Take the port from the banner's `Local:` line.
- Send three requests: as Alice, as Bob, and with no credentials. Assert a line containing
  ` alice "GET /`, one containing ` bob "GET /`, and for the 401 a line with `] "GET /` and
  no name.
- Use `recv_timeout` on every read so a failure can't hang CI, and kill the child at the
  end, also when an assertion fails (a guard that kills on drop).
- It must pass on Linux, macOS and Windows. If a platform can't run it, mark it `ignore`
  with the reason, as the other platform-limited tests do.

### 7. Docs

- **Commit:** `docs: document --auth and multiple users`
- **Depends on:** 4, 5
- **Files:** `README.md`, `docs/api.md`, `docs/architecture.md`, `docs/access-control.md`
- **Checks:** none (docs only)

`README.md`:

- Comparison table: the serv cell of "Multiple users or per-path permissions" becomes
  `Multiple users`. Leave the "dufs is a better fit" line: per-user permissions are still
  missing.
- A new `### Logins` section under Features, after Write mode. Cover: `--auth USER:PASS`,
  repeatable. `--username`/`--password` as the shorthand, and that both forms combine. Every
  user has the same rights. The username rules, and that `--username anyone` and
  `--username users` used to work and now stop serv (the compatibility exception). The log
  line with a name, with an example.
- Write mode bullets: "Auth on the network" names `--auth` next to `--username` and
  `--password`.
- More examples: add `serv --auth alice:pw1 --auth bob:pw2 ~/share`.
- Flag table: add one row for `--auth <USER:PASS>` above `--username`. Don't reword the
  other rows, because #32 edits them.
- Security and limits: replace "Auth is one shared login" with: every login has the same
  rights, and there are no per-user or per-folder permissions yet. Add that a password given
  as a flag is visible in the process list.

`docs/api.md`:

- Conventions, "Basic auth": credentials of any user defined with `--auth` or `--username`
  and `--password`. Every user has the same access. With no user defined, `Authorization`
  is ignored.
- `info`: `auth` is true when at least one user is defined.
- Write guard 4 and the startup sentence below the guards: "without a login" instead of
  "without `--username`".

`docs/architecture.md`: add `access/` to the project layout (users and the caller of a
request).

`docs/access-control.md`:

- Status line: #11 is built (`--auth`, `Caller`, the all-users check, the name in the log).
  The rest is still proposed.
- Under "Existing commands", extend the reserved-usernames bullet with the empty name and
  the name with `:`, and add the request log line as a visible change that isn't an access
  change. Take the wording from the Compatibility table above.

Write in the repo's doc style: short sentences, bold lead-ins on bullets, tables for
anything with rows.

### 8. `SERV_AUTH`, only if #32 has merged

- **Commit:** `feat(cli): read --auth from SERV_AUTH`
- **Depends on:** 6, 7
- **Files:** `src/cli.rs`, `tests/cli.rs`, `README.md`
- **Checks:** fmt, clippy, test

Before opening the PR, run `git fetch origin main` and look at `origin/main:src/cli.rs`.

- **#32 not merged** (only `SERV_USERNAME`, `SERV_PASSWORD` and `SERV_CACHE_DIR` have
  `env =`): skip this task. Say in the PR body that `--auth` has no env var and that
  whichever of #11 and #32 lands second adds `SERV_AUTH`.
- **#32 merged:** rebase onto `origin/main`, then add `env = "SERV_AUTH"` and
  `hide_env_values = true` to the `--auth` arg, in the style #32 used.
  - No `value_delimiter`: the variable holds one `USER:PASS`, because a password may hold
    any character. clap reads an env var only when the flag is absent, so `--auth` on the
    command line replaces it.
  - Add `SERV_AUTH` to the env list the helper in `tests/cli.rs` clears, and test the env
    form, the flag winning over it, and that the value is hidden in `--help`.
  - Add `SERV_AUTH` to the README row and the Logins section, as #32 documents the others.

## Unresolved

Nothing blocks the work. Two things to mention in the PR:

- The log line gains a name for existing `--username` setups, and lines are now written when
  serv answers. Both follow from the design, but neither is in its list of exceptions.
- `--auth` has no env var unless task 8 runs.
