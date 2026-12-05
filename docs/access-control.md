# Design: access control

Status: proposed, not built. This is the design asked for in [#4](https://github.com/codemonkey800/serv/issues/4). The access-control issues ([#11](https://github.com/codemonkey800/serv/issues/11) to [#16](https://github.com/codemonkey800/serv/issues/16)) implement it.

serv has one shared login and one `--write` switch today. This design replaces both with a single model: **rules** that say **who** may do **which operations** under **which folder**. Every existing command keeps its current behavior.

## Contents

- [The model in brief](#the-model-in-brief)
- [Operations](#operations)
- [Who](#who)
- [Rules](#rules)
- [Signing in](#signing-in)
- [Request flow](#request-flow)
- [Paths and symlinks](#paths-and-symlinks)
- [What each route checks](#what-each-route-checks)
- [Operations that span rules](#operations-that-span-rules)
- [Flags](#flags)
- [Config file](#config-file)
- [Startup checks](#startup-checks)
- [API changes](#api-changes)
- [Where the code goes](#where-the-code-goes)
- [Which issue builds what](#which-issue-builds-what)
- [Open questions](#open-questions)
- [Prior art](#prior-art)

## The model in brief

- **Five operations:** `read`, `upload`, `mkdir`, `rename`, `delete`. Every feature maps to one or more of them.
- **Three kinds of "who":** `anyone` (signed in or not), `users` (anyone signed in), and a user's name.
- **A rule belongs to a folder** and lists who may do what there. It covers the whole subtree.
- **The closest rule wins, whole.** A rule on a deeper folder replaces the one above it. Nothing is inherited from the rule above.
- **Allow only.** A rule grants. There are no deny entries. What a rule doesn't grant is refused.
- **Signing in never removes access.** A signed-in user gets what the rule gives `anyone`, `users` and their own name, combined.
- **One check function.** Every route asks `can(who, path, operation)`. Flags and the config file are two ways to write the same rule table.

## Operations

| Operation | Allows |
| --- | --- |
| `read` | Download a file, list a folder, search, thumbnails, metadata, subtitles, zip browsing, folder downloads. |
| `upload` | Create a new file. |
| `mkdir` | Create a new folder, including the folders an upload of `a/b/c.txt` creates on the way. |
| `rename` | Rename an entry in place, and move it between folders that share a rule. |
| `delete` | Delete an entry. Also needed, with `upload`, to replace an existing file. |

- **Operations are independent.** `upload` without `read` is a valid drop box where people can't see what others sent.
- **Shorthands** in flags and config: `write` is the four write operations, `all` is all five.
- **Search and archives are `read`, not separate operations.** They expose nothing `read` doesn't. If they need an off switch for cost reasons, that is a feature flag like `--no-thumbs`, not a permission.
- **Later features reuse these five.** See the mapping under [What each route checks](#what-each-route-checks).

## Who

| Name | Matches |
| --- | --- |
| `anyone` | Every request, with or without credentials. |
| `users` | Every request with valid credentials. |
| `<name>` | That one user. |

- **No groups.** `users` is the only group. See [open question 5](#open-questions).
- **Usernames** can't be empty, can't contain `:` (basic auth can't carry it), and can't be `anyone` or `users`.

## Rules

A rule is a folder plus a table of grants. Shown here in the config-file form:

```toml
[[access]]
path = "/"
allow = { anyone = "read", alice = "all" }
```

### How a rule is chosen

1. Take the path the request is about.
2. Pick the rule whose folder is the longest prefix of it, by whole segments. `/a` covers `/a/b` but not `/ab`.
3. In that one rule, combine the grants for `anyone`, for `users` if the caller is signed in, and for the caller's name.
4. The operation is allowed if it is in that set.

There is always a rule for `/`. Without one in the config, it is built from the flags.

### Why the closest rule replaces, not adds

| Option | Effect | Verdict |
| --- | --- | --- |
| Deeper rules only add grants | A subtree can never be stricter than its parent, so there are no private folders. | Rejected. |
| Each user's grants resolve separately, deepest first (dufs) | Locking a folder means adding an empty grant for every other user. A user added at `/` later gets into it unnoticed. | Rejected. |
| The closest rule replaces everything above it | A rule is the complete statement of access for its folder. Forgetting someone locks them out, which is the safe way to fail. | Chosen. |

The cost is repetition: an admin who should reach everything is named in every rule. That is the price of each rule being readable on its own.

### Global switches cap the rules

A rule can't grant what a global flag turns off.

| Flag | Effect on every rule |
| --- | --- |
| `--no-dotfiles` | Dotfiles stay refused and unlisted. |
| `-d false` | Listing, search, size and folder download stay off. `read` still serves files. |
| `--max-upload` | Applies to every upload. |
| `--follow-external-symlinks` | Still decides whether links leaving the root are served at all. |

## Signing in

serv keeps HTTP basic auth. curl, rclone and WebDAV clients all speak it, and it needs no server state.

### Reading the credentials

| Request has | Caller is |
| --- | --- |
| No `Authorization` header | Anonymous. |
| Valid credentials | That user. |
| Invalid credentials | Refused with 401, on every route. A typo never falls back to anonymous access. |

Every stored user is compared, in constant time, so timing doesn't reveal which names exist.

### The gate

- **If no rule grants `anyone` anything**, every anonymous request gets 401, including `/__serv/` assets. This is exactly today's behavior with `--username`.
- **Otherwise** anonymous requests go through and are checked per path. The UI shell, its assets, `/__serv/api/info` and the sign-in URL need no permission.

### When a check fails

| Caller | Response |
| --- | --- |
| Anonymous, and at least one user is defined | 401 `unauthorized` with `WWW-Authenticate: Basic realm="serv"`, so browsers prompt and scripts know to send credentials. |
| Anonymous, and no users are defined | 403 `forbidden`. |
| Signed in | 403 `forbidden`, with a message naming the operation and folder. |

The check uses the path, not what is on disk, so a refusal doesn't reveal whether the path exists. It does reveal that a rule covers it. See [open question 4](#open-questions).

### Signing in from the browser

Browsers only send basic credentials after a 401. With anonymous read, a visitor never gets one, so the UI needs a sign-in link.

- **`GET /__serv?login&next=<path>`** returns 401 until the request carries valid credentials, then 303 to `next`.
- **`next`** must be a local path: one leading `/`, no `//`, no backslash. Anything else redirects to `/`.
- **The URL sits at root depth on purpose.** Browsers reuse basic credentials without being asked only for paths at or below the folder of the URL that was challenged. A challenge at `/__serv/api/login` would cover `/__serv/api/` only, and file requests would stay anonymous. A challenge at `/__serv` covers the whole origin. This must be confirmed in Chrome, Firefox and Safari before the UI is built ([open question 3](#open-questions)).
- **No sign-out.** Basic auth has no reliable one. The UI shows who is signed in and nothing more.

## Request flow

```mermaid
flowchart TD
  reqIn["Request"] --> credCheck{"Authorization header?"}
  credCheck -->|"none"| anonNode["Caller is anonymous"]
  credCheck -->|"valid"| userNode["Caller is that user"]
  credCheck -->|"invalid"| deny401["401 with challenge"]
  anonNode --> gateCheck{"Does any rule grant<br/>anyone anything?"}
  gateCheck -->|"no"| deny401
  gateCheck -->|"yes"| routeNode["Route works out<br/>the operation and path"]
  userNode --> routeNode
  routeNode --> askedCheck{"Rule for the path<br/>as asked allows it?"}
  askedCheck -->|"no"| denyNode["401 if anonymous and users exist<br/>else 403"]
  askedCheck -->|"yes"| resolveNode["safe_path resolves the path"]
  resolveNode --> targetCheck{"Rule for the real<br/>location allows it?"}
  targetCheck -->|"no"| denyNode
  targetCheck -->|"yes"| doneNode["Handler runs"]
```

## Paths and symlinks

A request is checked twice: once against the path as asked, and once against where it really lands. Both must pass. This is what dufs does.

| Topic | Decision |
| --- | --- |
| Rule folders | Canonicalized at startup. Each must be an existing folder inside the root. A typo stops serv instead of leaving a folder under its parent's rule. |
| Path as asked | The decoded segments, checked before the filesystem is touched. |
| Real location | The canonical path from `safe_path::resolve`, relative to the canonical root. This also covers case-insensitive filesystems, where `/PRIVATE` and `/private` are one folder. |
| Symlink inside the root | The link's path and its target must both allow the operation. A link from a public folder into a private one doesn't open it. |
| Symlink leaving the root | With `--follow-external-symlinks`, only the link's path is checked. The target has no path inside the root. |
| Missing path | Checked through its deepest existing ancestor, so a 404 never reveals what exists inside a folder the caller can't read. |
| New entry | Checked against the canonical parent folder plus the new name. Writes never follow links out of the root, as today. |
| Names in listings and search | A name shows when the caller has `read` on the folder holding it. Opening it then needs both checks. |
| Walkers that follow links | Folder download follows links inside the root. Each followed link is checked against its target. |
| Hard links | Can't be detected. A hard link in a public folder exposes the file. |
| Rules on files | Not supported. Rules are per folder ([open question 7](#open-questions)). |

## What each route checks

### Today's routes

| Route | Needs |
| --- | --- |
| `GET`, `HEAD` on a file | `read`. |
| Folder page, `index.html`, `?view`, `?browse` | `read` on the folder. A 401 here is what makes a shared private link prompt for sign-in. |
| `--spa` file, `404.html` | `read` on that file, else the built-in 404. |
| `-P` proxy fallback | `read` on the path as asked. |
| `list` | `read` on the folder. Child folders the caller can't read are left out. |
| `search` | `read` on the scope folder. Hits the caller can't read are dropped at query time. The index stays shared. |
| `size` | `read`. Subtrees the caller can't read are skipped. The 30-second cache is keyed by caller as well as path. |
| `download` | `read`. Subtrees the caller can't read are skipped. |
| `meta`, `thumb`, `subtitles`, `vtt`, `zip/list`, `zip/entry` | `read` on the file. The thumbnail cache stays shared, since the check runs first. |
| `livereload` events | Each subscriber only gets changes under folders it can read. |
| `fs/upload` | `upload` on the target folder. `mkdir` on each folder it has to create. `delete` too when `overwrite=1` replaces a file. |
| `fs/mkdir` | `mkdir` on the parent folder. |
| `fs/rename` | `rename` on the entry and on the folder holding it. |
| `fs/delete` | `delete` on the entry and on the folder holding it. See [recursive delete](#operations-that-span-rules). |
| `info`, `/__serv/assets/*`, `livereload.js`, `/__serv?login` | Nothing beyond the gate. |

- **A hidden folder can still hold a visible one.** If `/a` grants nothing and `/a/b` grants `read`, `/a` is left out of listings but `/a/b/` works by URL.
- **Caching.** When any user is defined, file responses with `-c` send `private` in `Cache-Control`, so a shared cache can't hand one user's file to another.

### Planned features

| Feature | Needs |
| --- | --- |
| Move ([#17](https://github.com/codemonkey800/serv/issues/17)) | See [below](#operations-that-span-rules). |
| `curl -T` ([#22](https://github.com/codemonkey800/serv/issues/22)), resumable uploads ([#23](https://github.com/codemonkey800/serv/issues/23)), pastebin ([#19](https://github.com/codemonkey800/serv/issues/19)) | `upload`, plus `delete` to replace a file. |
| Edit in the browser ([#24](https://github.com/codemonkey800/serv/issues/24)) | New file: `upload`. Existing file: `read`, `upload` and `delete`. |
| SHA-256 ([#38](https://github.com/codemonkey800/serv/issues/38)), tar download ([#37](https://github.com/codemonkey800/serv/issues/37)) | `read`. |
| Read-only WebDAV ([#46](https://github.com/codemonkey800/serv/issues/46)) | `PROPFIND`, `GET`, `HEAD`: `read`, with the same listing filter. |
| Read-write WebDAV | `PUT`: as upload. `MKCOL`: `mkdir`. `DELETE`: as delete. `MOVE`: as move. `COPY`: `read` at the source, `upload` or `mkdir` at the destination. |

## Operations that span rules

| Operation | Rule |
| --- | --- |
| Recursive delete | The caller needs `delete` in every rule inside the folder. If one refuses, nothing is deleted and the response is 403. This is a lookup in the rule table, not a walk of the disk. |
| Rename or move a folder that has a rule at or below it | Always refused with 403, for every user. Rules are bound to paths, so moving the folder would silently drop its protection. |
| Move within one rule | `rename`. |
| Move between two rules | `read` and `delete` at the source. `upload` at the destination for a file, `mkdir` and `upload` for a folder. |

A move between rules changes who can see the entry, so it is treated as what it amounts to: a copy followed by a delete.

## Flags

Flags cover one shape: every user has the same rights, visitors may get read access, and each write operation may be limited to one folder. Anything where users differ needs the [config file](#config-file).

### New and changed flags

| Flag | Meaning | Issue |
| --- | --- | --- |
| `--auth <USER:PASS>` | Adds a user. Repeatable. | [#11](https://github.com/codemonkey800/serv/issues/11) |
| `--username`, `--password` | Unchanged. Shorthand for one `--auth`. | |
| `--auth-file <FILE>` | Adds users from a file. | [#13](https://github.com/codemonkey800/serv/issues/13) |
| `--allow-upload[=DIR]`, `--allow-mkdir[=DIR]`, `--allow-rename[=DIR]`, `--allow-delete[=DIR]` | Grants one write operation, everywhere or only under `DIR`. | [#14](https://github.com/codemonkey800/serv/issues/14), [#15](https://github.com/codemonkey800/serv/issues/15) |
| `--write` | Unchanged. All four write operations everywhere. | |
| `--anonymous[=DIR]` | Lets visitors who aren't signed in read, everywhere or only under `DIR`. Needs at least one user. | [#16](https://github.com/codemonkey800/serv/issues/16) |
| `--unsafe-open-write` | Unchanged in spirit. See [startup checks](#startup-checks). | |

Optional values need `=`, like `--cors`, so `serv --allow-upload inbox` serves `inbox`.

### How flags become rules

The flags grant to a **default group**: `anyone` when no users are defined, `users` when at least one is.

1. The `/` rule gives the default group `read`, plus `--write` and every `--allow-*` given without a folder.
2. `--anonymous` adds `anyone = read` to the `/` rule.
3. Each folder named by a flag gets its own rule, shallowest first. It starts as a copy of the closest rule above it, then adds what the flag grants.

A flag given with a folder grants nothing at `/`.

### Existing commands

| Command | Rules | Change |
| --- | --- | --- |
| `serv` | `/`: anyone = read | None. |
| `serv --write` | `/`: anyone = all | None. |
| `serv --username u --password p` | `/`: users = read | None. `anyone` holds nothing, so the gate sends 401 on every route. |
| `serv --username u --password p --write` | `/`: users = all | None. |

### New commands

| Command | Rules |
| --- | --- |
| `serv --auth me:pw --write --anonymous` | `/`: anyone = read, users = all. Anyone looks, only signed-in users change things. |
| `serv --auth a:1 --auth b:2 --write` | `/`: users = all. Two logins, same rights. |
| `serv --allow-upload=inbox` | `/`: anyone = read. `/inbox`: anyone = read, upload. |
| `serv --allow-upload --allow-delete=trash` | `/`: anyone = read, upload. `/trash`: anyone = read, upload, delete. |
| `serv --auth me:pw --anonymous=pub` | `/`: users = read. `/pub`: anyone = read, users = read. |

The two commands without users grant `anyone` a write operation, so off loopback they need `-a 127.0.0.1` or `--unsafe-open-write`. See [startup checks](#startup-checks).

## Config file

The config file ([#33](https://github.com/codemonkey800/serv/issues/33)) can write any rule. The examples use TOML only for illustration. The format is that issue's decision.

```toml
[[user]]
name = "alice"
password = "sha256:..."

[[user]]
name = "bob"
password = "sha256:..."

# Everyone can browse. Alice runs the place.
[[access]]
path = "/"
allow = { anyone = "read", alice = "all" }

# Each person's own folder. Nobody else gets in, visitors included.
[[access]]
path = "/home/bob"
allow = { bob = "all", alice = "all" }

# A blind drop box: anyone can add files, only Alice sees them.
[[access]]
path = "/drop"
allow = { anyone = "upload", alice = "all" }
```

- **A grant** is one operation, a list of them, or `write` or `all`.
- **Users** from `--auth`, `--auth-file` and the file are combined. A name defined twice is an error.
- **Flags and rules on the same folder are an error.** If the file has a rule for `/`, then `--write`, `--allow-*` or `--anonymous` aimed at `/` stops serv with a message naming both. Silent precedence either way would hide a grant.
- **Flags and rules on different folders combine.** The flags build their rules first, as above.
- **A drop box still answers 409** when a name is taken, so an uploader without `read` can learn that a name exists.

## Startup checks

serv refuses to start when:

| Condition | Reason |
| --- | --- |
| A rule's folder is missing, isn't a folder, or is outside the root | Likely a typo that would leave the real folder unprotected. |
| A rule names a user that isn't defined | Same. |
| Two rules resolve to the same folder | Ambiguous. |
| A username is empty, contains `:`, is reserved, or is defined twice | |
| `--anonymous` without any user | It would do nothing. |
| Any rule grants `anyone` a write operation on a non-loopback address, without `--unsafe-open-write` | Today's `--write` check, widened to the model. |

## API changes

### `/__serv/api/info`

```json
{ "auth": true, "user": "alice", "signIn": "/__serv?login", "writable": true }
```

| Field | Meaning |
| --- | --- |
| `auth` | Unchanged: at least one user is defined. |
| `user` | New. The signed-in name, or `null`. |
| `signIn` | New. The sign-in URL when the caller is anonymous and users are defined, else `null`. The UI shows a "Sign in" link when it is set. |
| `writable` | Now per caller: true when they hold any write operation in any rule. The UI uses it to decide whether to load the write code at all. |

### Listing

```json
{ "path": "/inbox/", "parent": "/", "can": ["read", "upload"], "writable": true, "entries": [] }
```

- **`can`** is new: the caller's operations in this folder. The UI shows upload, new folder, rename and delete from it. Viewers use the parent folder's listing.
- **`writable`** stays, as "any write operation in `can`".
- **Permissions vary by folder**, which is why they live on the listing and not on `info`.
- **The server is the authority.** A hidden button is a courtesy. A folder that has its own rule can still refuse a rename the listing suggested.

### Errors

| Code | Status | When |
| --- | --- | --- |
| `unauthorized` | 401 | Unchanged code. Now also sent when an anonymous caller lacks a permission and users are defined. |
| `forbidden` | 403 | Unchanged code. Now also sent when a rule refuses a signed-in caller. |
| `write_disabled` | 403 | Narrowed: no rule grants any write operation to anyone, or a write guard failed. |

### Write guards

The four guards in [`api.md`](api.md) stay, in the same order, with two changes.

- **Guard 1** was "`--write` is on". It becomes "some rule grants a write operation", followed by the permission check for this caller and path.
- **Guard 4**, the DNS rebinding check, applied "without `--username`". It now applies to every anonymous request. A signed-in request is safe, because browsers bind basic credentials to the hostname.

## Where the code goes

| File | Change |
| --- | --- |
| `src/access/mod.rs` (new) | `Op` as a bit set, `Caller` (anonymous or a user), `Rule`, `Access`. `Access::can(caller, rel, op)` and `Access::rules_under(rel)`. Building rules from flags and config. Unit tests for every row of the flag tables above. |
| `src/config.rs` | Users, the new flags, and the startup checks. `has_auth()` becomes "any user is defined". |
| `src/layers/mod.rs` | The auth layer checks every user, applies the gate, and puts the `Caller` in the request extensions. The request log can print the name. |
| `src/state.rs` | `AppState` holds `Arc<Access>`, built once the root is canonical. |
| `src/safe_path.rs` | `Resolved` gains the canonical root-relative path, `None` when the target is outside the root. |
| `src/api/mod.rs` | One `authorize(state, caller, resolved, op)` helper that runs both path checks and builds the 401 or 403. The `/__serv?login` route. |
| `src/api/*.rs`, `src/files/mod.rs`, `src/fallback.rs` | Each handler calls `authorize` with its row from the table above. |
| `src/api/list.rs`, `src/search/mod.rs`, `src/archive/download.rs`, `src/livereload/mod.rs` | The read filters. |
| `src/write/mod.rs`, `src/api/fs.rs` | Per-operation checks, the recursive delete rule, and the pinned-folder rule. |
| `web/src` | `can` drives the write buttons. A "Sign in" link and the signed-in name in the header. |
| `tests/access.rs` (new), `tests/security.rs` | One test per row of the route table, plus symlink, case and missing-path cases. The existing auth and write suites must pass unchanged, which pins compatibility. |

Rule lookup is a scan over a handful of rules, longest first. No trie is needed.

## Which issue builds what

| Issue | Builds | Can skip for now |
| --- | --- | --- |
| [#11](https://github.com/codemonkey800/serv/issues/11) Multiple users | `--auth`, `Caller`, the all-users check, the name in the log. | Rules. Every user is in `users` and the `/` rule is the only one. |
| [#12](https://github.com/codemonkey800/serv/issues/12) Hashed passwords | How a password is verified. | The model doesn't care. |
| [#13](https://github.com/codemonkey800/serv/issues/13) Auth file | One more source of users. | |
| [#14](https://github.com/codemonkey800/serv/issues/14) Write switches | `Op`, `--allow-*`, per-operation checks, `can` in the listing. | More than one rule. |
| [#15](https://github.com/codemonkey800/serv/issues/15) Subfolder limit | `=DIR`, rule lookup, both path checks for writes, recursive delete and pinned folders. | Read filters. Flags alone can't make `read` differ between folders until `--anonymous=DIR`. |
| [#16](https://github.com/codemonkey800/serv/issues/16) Per-folder rules | `--anonymous`, the gate, the sign-in URL and UI, every read filter, config `access` rules. | |
| [#33](https://github.com/codemonkey800/serv/issues/33) Config file | The `user` and `access` keys. | |

## Open questions

Each has a recommendation. The design above assumes it.

| # | Question | Recommendation | Why |
| --- | --- | --- | --- |
| 1 | Should a deeper rule replace the one above, or add to it? | Replace. | Each rule reads on its own, and a mistake locks out instead of letting in. The cost is naming the admin in every rule. |
| 2 | Basic auth or a session cookie? | Basic auth. | No server state, and curl, rclone and WebDAV work as is. A cookie would fix sign-out but adds sessions and a CSRF surface. |
| 3 | Does a challenge at `/__serv` make browsers send credentials on every path? | Test Chrome, Firefox and Safari before building the UI for #16. | It follows from the basic auth spec, but it wasn't tested here. If a browser disagrees, the fallback is question 2's cookie. |
| 4 | Refuse with 401 or 403, or hide with 404? | 401 or 403. | A 404 would stop browsers prompting on a shared private link. The refusal reveals only that a rule exists. |
| 5 | Named groups? | Not yet. | `users` covers "anyone signed in". Groups can be added as one more kind of name without changing how rules resolve. |
| 6 | A flag that writes a full rule? | No. Config file only. | It needs a small language on the command line, with quoting problems for paths and passwords. dufs's `user:pass@/a:rw,/b` shows the cost. |
| 7 | Rules on single files? | No. Folders only. | Listings then need one check per folder, not per entry. |
| 8 | Is `--anonymous` the right name? | Yes, over `--public`. | `serv public` already means "serve the `public` folder", and `./public` is the default root. |
| 9 | Should `--write` take a folder too? | Not now. | The `--allow-*` switches cover it, and it is easy to add later. |
| 10 | Lockout or delay after wrong passwords? | Out of scope here. | It is about guessing, not about who may do what. Worth its own issue once hashed passwords land. |

## Prior art

Read from each project's README in December 2026, not from running them.

| Topic | dufs | miniserve | This design |
| --- | --- | --- | --- |
| Users | `-a user:pass@/path:rw,/path2`. No name means anonymous: `-a @/`. | Repeatable `-a user:pass`, plus `--auth-file`. | Users and rules are separate. `--auth` only carries credentials. |
| Paths | Per user. With `/:rw,/dir1` the user is read-write at `/` and read-only under `/dir1`. | None for reading. | Per folder, shared by all users. The closest rule replaces. |
| Operations | Read-only or read-write per path, capped by global `--allow-upload`, `--allow-delete`, `--allow-search`, `--allow-archive`. | Global `-u [DIR]` upload, `-U` mkdir, `-R [DIR]` delete. | Five operations in every rule. `--allow-*[=DIR]` is the flag form. |
| Stricter subtrees | A folder move is refused when the subtree holds stricter paths. | Not applicable. | Recursive delete needs `delete` in every rule inside. Renaming or moving a folder with a rule inside is always refused. |
| Symlinks | Checks the path and the link target (per issue #4). | Not applicable. | Both checks. |
| Hashed passwords | sha-512 crypt (`$6$`). | `user:sha256:hex`, `user:sha512:hex`. | Left to [#12](https://github.com/codemonkey800/serv/issues/12). |

- [dufs](https://github.com/sigoden/dufs)
- [miniserve](https://github.com/svenstaro/miniserve)
- [RFC 7617: the basic authentication scheme](https://www.rfc-editor.org/rfc/rfc7617), section 2.2 on which paths reuse credentials
