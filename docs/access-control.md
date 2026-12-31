# Design: access control

Status: built, with a few parts still proposed. [#11](https://github.com/codemonkey800/serv/issues/11) and [#33](https://github.com/codemonkey800/serv/issues/33) are done: `--auth`, `Caller`, the all-users check, the name in the request log, and the config file with its `[[user]]` list. [#12](https://github.com/codemonkey800/serv/issues/12) is done: `sha256:` and `sha512:` hashed passwords, compared as fixed-length digests, and `--hash-password`. [#108](https://github.com/codemonkey800/serv/pull/108) added salted Argon2id hashes, now what `--hash-password` prints, and failed sign-in throttling. [#14](https://github.com/codemonkey800/serv/issues/14) is done: `Op`, the `--allow-*` switches (four then, five since #24), a check per operation on each write route, and `can` in the listing and `info`. [#15](https://github.com/codemonkey800/serv/issues/15) is done: the `=DIR` form of the four switches, rule lookup (the closest rule wins), both path checks for writes, and pinned folders. [#17](https://github.com/codemonkey800/serv/issues/17) is done: `fs/move`, with permissions based on whether the move crosses access rules. [#16](https://github.com/codemonkey800/serv/issues/16) is done: `--anonymous[=DIR]`, the `[[access]]` rules in the config file with their startup checks, the gate that lets anonymous requests through when a rule grants `anyone` something, one `read` check on every route (against the path as asked and the real location, answering 401 or 403), every read filter, the sign-in URL `/__serv?login` with its UI, and `Content-Security-Policy: sandbox` where a limited caller can upload. [#13](https://github.com/codemonkey800/serv/issues/13) is done: `--auth-file`, a file of `USER:PASS` lines (blank lines and `#` comments skipped, nothing trimmed) that adds to the other user sources, with startup checks for an unreadable file, a bad line, no users and a file inside the served folder, and a warning on Unix when group or others can access it. [#22](https://github.com/codemonkey800/serv/issues/22) is done: `curl -T`, a `PUT` on a file's own path that goes through the same upload code as `fs/upload`, for a signed-in caller only, with `If-Match`, `If-None-Match` and `If-Unmodified-Since` on both upload routes. [#24](https://github.com/codemonkey800/serv/issues/24) is done: `edit`, a sixth operation with `--allow-edit[=DIR]`, and `fs/edit`, which saves a text file of at most 1 MiB with that operation alone. [#23](https://github.com/codemonkey800/serv/issues/23) is done: resumable uploads with `PATCH`, on `fs/upload` and on a file's own path, under the same `upload` checks and with no new permission. [#103](https://github.com/codemonkey800/serv/issues/103) is done: read-write WebDAV under `/dav/` (`PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`, `LOCK`, `UNLOCK`, `PROPPATCH`) for signed-in callers, through the same write code and checks, with no new permission. [#128](https://github.com/codemonkey800/serv/issues/128) is done: writes that aren't signed in also work on the hostnames listed in `--allowed-hosts`. [#131](https://github.com/codemonkey800/serv/issues/131) is done: `--trash` moves deleted entries to `.serv-trash`, under the same `delete` checks and with no new permission. [#134](https://github.com/codemonkey800/serv/issues/134) is done: `--auth-header` and `--trusted-proxy`, so a reverse proxy that already signs people in can name the caller, and users without a password. Still proposed: a browser upload page for folders without `read` ([open question 11](#open-questions)). This is the design asked for in [#4](https://github.com/codemonkey800/serv/issues/4). The access-control issues ([#11](https://github.com/codemonkey800/serv/issues/11) to [#16](https://github.com/codemonkey800/serv/issues/16)) implement it.

serv has several logins, all with the same rights, and one `--write` switch today. This design replaces both with a single model: **rules** that say **who** may do **which operations** under **which folder**. Existing commands keep their current behavior, with two small exceptions listed under [Existing commands](#existing-commands).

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
- [What the model protects against](#what-the-model-protects-against)
- [Flags](#flags)
- [Config file](#config-file)
- [Startup checks](#startup-checks)
- [API changes](#api-changes)
- [Where the code goes](#where-the-code-goes)
- [Which issue builds what](#which-issue-builds-what)
- [Open questions](#open-questions)
- [Prior art](#prior-art)

## The model in brief

- **Six operations:** `read`, `upload`, `mkdir`, `rename`, `delete`, `edit`. Every feature maps to one or more of them.
- **Three kinds of "who":** `anyone` (signed in or not), `users` (anyone signed in, by password or through a [trusted proxy](#a-name-from-a-trusted-proxy)), and a user's name.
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
| `edit` | Create a text file, or replace one, with `fs/edit`: the browser's editor and New file. It needs nothing else, and it is narrower than `upload` plus `delete`: UTF-8 text of at most 1 MiB, one name with no `/`, and an existing target that is itself a regular UTF-8 text file of at most 1 MiB. |

- **Operations are independent.** `upload` without `read` is a valid drop box where people can't see what others sent. For now it works through the API only, not the browser UI. See [Config file](#config-file).
- **Shorthands** in flags and config: `write` is the five write operations, `all` is all six.
- **Search and archives are `read`, not separate operations.** They expose nothing `read` doesn't. If they need an off switch for cost reasons, that is a feature flag like `--no-thumbs`, not a permission.
- **Later features reuse these six.** See the mapping under [What each route checks](#what-each-route-checks).

## Who

| Name | Matches |
| --- | --- |
| `anyone` | Every request, with or without credentials. |
| `users` | Every request that is signed in: with valid credentials, or named by a [trusted proxy](#a-name-from-a-trusted-proxy). |
| `<name>` | That one user. |

- **No groups.** `users` is the only group. See [open question 5](#open-questions).
- **Usernames** can't be empty, can't contain `:` (basic auth can't carry it), can't contain control characters (a newline would forge a line in the request log), can't be `anyone` or `users`, and can't be `sha256` or `sha512` in any case (that is a hash with its `USER:` part missing). Spaces are allowed. The reserved names used to be valid, so this is one of the two [compatibility exceptions](#existing-commands).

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
| `--hide` | Hidden names stay refused and unlisted. |
| `-d false` | Listing, search, size and folder download stay off. `read` still serves files. |
| `--max-upload` | Applies to every upload. |
| `--upload-mode` | Applies to every uploaded file. There is no per-folder mode. |
| `--follow-external-symlinks` | Still decides whether links leaving the root are served at all. |

## Signing in

serv keeps HTTP basic auth. curl, rclone and WebDAV clients all speak it, and it needs no server state. The one other way to sign in is a [name from a trusted proxy](#a-name-from-a-trusted-proxy).

### Reading the credentials

| Request has | Caller is |
| --- | --- |
| No `Authorization` header | Anonymous, unless a trusted proxy names the user. |
| Valid credentials | That user. |
| Invalid credentials | Refused with 401, on every route except `/__serv/health`. A typo never falls back to anonymous access. |

Every stored user is compared, in constant time, so timing doesn't reveal which names exist. `ct_eq` on slices of different lengths returns early, so a password is never compared as written. serv hashes every password with SHA-256 when it builds the user list (or keeps the hash it was given), hashes the presented password once per scheme, and compares digests of one fixed length. The timing doesn't show the length of a password. One leak remains: a name is compared as written, so the timing shows whether a guessed name has the length of a stored one. A user without a password never matches, and signing in as one takes the same path as a wrong password.

### A name from a trusted proxy

With `--auth-header NAME` and `--trusted-proxy`, a reverse proxy that already signs people in names the caller in the `NAME` header, so nobody needs a second serv password ([#134](https://github.com/codemonkey800/serv/issues/134)). It is off by default, and `NAME` has no default.

- **Only a listed peer is believed.** The header is text that any client can send. `--trusted-proxy` takes IP addresses, CIDR ranges and `unix`, and they are compared with the other end of the connection (an IPv4-mapped address as its IPv4 form). serv never reads `X-Forwarded-For` or the PROXY protocol for this, both being things a sender writes. Hostnames aren't looked up, since a lookup at startup goes stale and one per request can be spoofed. A prefix of 0 would trust everyone and is refused.
- **A Unix socket peer has no address**, so no address or range matches it. `unix` trusts every connection on every Unix socket serv listens on, which leaves the socket file's permissions (mode `0660`, owner and group) as the only protection. A request with no peer information at all is never trusted.
- **From anyone else the header is refused, not ignored.** The request is a 403 `auth_header_refused` whatever else it carries, `Authorization` included, so a spoofed header gets nothing, not even the anonymous view. A wrong `--trusted-proxy` then shows on the first request, instead of users quietly becoming anonymous. serv logs one warning for the first such refusal, with the header and the peer. The response names neither.
- **`Authorization` wins over the header.** It is checked as if there were no header: a valid one is that user, signed in by password, and an invalid one is a 401, never the header's name. A credential serv verified itself beats a claim passed along, and one that fails never falls back to anything. A proxy that does its own basic auth forwards the client's `Authorization` unless told not to, and serv checks it against its own users. Clear it at the proxy, or keep it on purpose where the serv password is the same and `curl -T` or WebDAV writes go through the proxy.
- **Only declared users can be named**, with or without a password. serv never creates a user from the header, so a rule that names an unknown user still stops serv. The first name it doesn't know is logged, once. A user without a password is a `[[user]]` with no `password`, or a bare `USER` in `--auth`, `SERV_AUTH`, the `auth` key or an auth file line. All need `--auth-header`, so without it a missing `:` is still caught as a mistake. `USER:` is a user with an empty password, not a user without one.
- **A header identity is ambient, like a cookie.** A browser sends the proxy's sign-in along with requests that other sites start. So the name reads, and writes through `/__serv/api/fs/*` with every [write guard](#write-guards), but never opens the raw `PUT` door or the WebDAV write verbs.
- **The hostname has to be one DNS can't rebind.** A page that points its own name at serv is same-origin, so its script can set the header itself, from a browser on a trusted address. So without `--allowed-hosts`, a header with a value and no `Authorization` is taken only under an IP address, `localhost` or `*.localhost`, and anything else is a 403 `host_not_allowed`, for reads and writes alike. It is checked before the name, so such a page can't find out who is declared. A proxy that replaces `Host` with serv's address hides the visitor's hostname from this check, so it has to pass the original on.
- **No CORS for a header identity.** A proxy that knows people by their connection, like Tailscale Serve, adds the header to any site's `fetch`, and `--cors` would let that site read the answer. So no response to a header identity carries an `Access-Control-*` header, preflights included. A `-P` upstream's are removed too, with or without `--cors`, because serv can't tell whether the upstream allowed for a sign-in that any site's request picks up. A header from `--header` is the admin's own and still sent.
- **The throttle isn't involved.** There is no secret to guess, so a header sign-in isn't counted and doesn't clear the failure count, and it keeps working while the proxy's address is locked out. A refused header isn't counted either: one user the proxy knows and serv doesn't would lock out everyone behind that proxy.
- **The header stays on the request**, so a `-P` upstream gets it as the trusted proxy sent it. Unlike `Authorization` it is no secret.

The header's value, from a trusted proxy, with no `Authorization` and under a hostname the header is taken on:

| Value | Result | Why |
| --- | --- | --- |
| Absent or empty | As without the header: anonymous at an open gate, else 401. | A proxy that fills the header from an empty variable names nobody. |
| Sent more than once | 403 | A proxy that appends instead of replacing lets the client's own copy through. serv never picks one. |
| Not valid UTF-8 | 403 | No name can match. |
| One value | The whole value is the name: compared exactly and case-sensitively, never split on commas or decoded. | Usernames may hold spaces and commas. |
| A name that isn't declared, `anyone` and `users` included | 403 | Never anonymous, never created. |

The header name can't be one that HTTP, the browser, serv or `-P` forwarding already uses, such as `Authorization`, `Cookie`, `Host`, `X-Forwarded-For` or anything that starts with `Sec-`.

### The gate

The gate is checked from the top. "Header" is the `--auth-header` header, and "trusted" means the peer is in `--trusted-proxy`.

| # | Request | Result |
| --- | --- | --- |
| 1 | `/__serv/health` | Anonymous, whatever it carries. |
| 2 | No user defined | Anonymous. `Authorization` is ignored. (`--auth-header` can't be on: it needs a user.) |
| 3 | Header present (any value), peer not trusted | 403 `auth_header_refused`, whatever `Authorization` says. Not counted by the throttle. |
| 4 | `Authorization` present and client locked out | 429 with `Retry-After`. |
| 5 | `Authorization` valid | That user, signed in by password. A header from a trusted peer is not read. |
| 6 | `Authorization` present and not valid | 401. Never anonymous, never the header's name. Counted. |
| 7 | No `Authorization`, trusted peer, header with any value, `--allowed-hosts` off and a host that is neither an IP address nor `localhost` | 403 `host_not_allowed`, whatever the value. |
| 8 | No `Authorization`, trusted peer, header sent more than once or not UTF-8 | 403 `auth_header_refused`. |
| 9 | No `Authorization`, trusted peer, header names a declared user | That user, signed in by header. The throttle is not touched. |
| 10 | No `Authorization`, trusted peer, header names anyone else | 403 `auth_header_refused`. Never anonymous. |
| 11 | No `Authorization`, no header (or an empty one from a trusted peer), no rule grants `anyone` anything | 401. |
| 12 | No `Authorization`, no header (or an empty one from a trusted peer), some rule grants `anyone` something | Anonymous. Each route checks its own path. |

Every combination of peer, header and `Authorization`, for requests that reach rows 3 to 12:

| Peer | Header | `Authorization` | Outcome | Row |
| --- | --- | --- | --- | --- |
| any | off (`--auth-header` unset) | any | As if it weren't sent: the header is an ordinary header. | 4-6, 11, 12 |
| untrusted | present, any value | absent, valid, invalid or locked out | 403 | 3 |
| untrusted | absent | absent | anonymous or 401 | 11, 12 |
| untrusted | absent | valid | password user | 5 |
| untrusted | absent | invalid | 401, counted | 6 |
| untrusted | absent | locked out | 429 | 4 |
| trusted | absent or empty | absent | anonymous or 401 | 11, 12 |
| trusted | absent or empty | valid | password user | 5 |
| trusted | absent or empty | invalid | 401, counted | 6 |
| trusted | absent or empty | locked out | 429 | 4 |
| trusted | declared name | absent | header user | 9 |
| trusted | declared name | valid (same or another name) | password user of the `Authorization` | 5 |
| trusted | declared name | invalid | 401, counted | 6 |
| trusted | declared name | locked out | 429 | 4 |
| trusted | any value, host not taken | absent | 403 `host_not_allowed` | 7 |
| trusted | undeclared, repeated or not UTF-8 | absent | 403 | 8, 10 |
| trusted | undeclared, repeated or not UTF-8 | valid | password user | 5 |
| trusted | undeclared, repeated or not UTF-8 | invalid | 401, counted | 6 |
| trusted | undeclared, repeated or not UTF-8 | locked out | 429 | 4 |

"Untrusted" includes a Unix socket peer without `--trusted-proxy unix`.

- **A closed gate covers everything**, `/__serv/` assets included, apart from `/__serv/health`. A setup with no users and no `anyone` grant can't start, so there is always someone who can get past its 401 ([startup checks](#startup-checks)).
- **The challenge.** A 401 carries `WWW-Authenticate` only when some user has a password, as a browser's login dialog could send nothing else that works. Which requests then get it is under [When a check fails](#when-a-check-fails).
- **WebDAV is the exception to the open gate.** With `--webdav` and a user with a password, a request under `/dav` with no `Authorization` always gets 401 with the challenge, before the table above: even when `anyone` can read, and whether or not it carries the header. So WebDAV keeps using passwords wherever one exists, and a user without one can't mount that server, even to read. With only users without a password there is no challenge, and `/dav` is read-only for them. See [open question 14](#open-questions).
- **Past an open gate** anonymous requests are checked per path. The UI's static assets, `/__serv/api/info`, `/__serv/health`, `/robots.txt` and the sign-in URL need no permission. The folder page itself is checked like any other path.

### When a check fails

| Caller | Response |
| --- | --- |
| Anonymous, and at least one user is defined | 401 `unauthorized` with `WWW-Authenticate: Basic realm="serv"` when some user has a password, so browsers prompt and scripts know to send credentials. A request from the UI, or a sub-resource request such as an image or `EventSource`, gets the 401 without the challenge ([open question 13](#open-questions)). |
| Anonymous, and no users are defined | 403 `forbidden`. |
| Signed in, by password or by the header | 403 `forbidden`, with a message naming the operation and folder. |

The message for a refused read is `read is not allowed at <path as asked>`, for example `read is not allowed at /private/s.txt`. A refused write keeps `<operation> is not allowed in <folder>`. Neither names the real location, so a link into a private folder doesn't reveal where it points.

The check uses the path, not what is on disk, so a refusal doesn't reveal whether the path exists. It does reveal that a rule covers it. See [open question 4](#open-questions).

### Signing in from the browser

Browsers only send basic credentials after a 401. With anonymous read, a visitor never gets one, so the UI needs a sign-in link.

- **`GET /__serv?login&next=<path>`** returns 401 until the caller is signed in, by valid credentials or a trusted proxy's header, then 303 to `next`. With no user who has a password there is nothing a browser could sign in with, so it answers 404 `not_found` like any unknown route, and `info.signIn` is `null`. (At a closed gate an anonymous request gets the gate's 401 first.)
- **`next`** is a root-relative path, without the `--path-prefix`: the server adds the prefix to `Location`, and `info.signIn` carries it. It is percent-decoded first, then must be a local path: one leading `/`, no `//`, no backslash, no control characters. Anything else redirects to `/`. Browsers drop tabs and newlines from URLs, so without this `/%09/evil.example` would become `//evil.example`.
- **The URL sits at root depth on purpose.** Browsers reuse basic credentials without being asked only for paths at or below the folder of the URL that was challenged. A challenge at `/__serv/api/login` would cover `/__serv/api/` only, and file requests would stay anonymous. A challenge at `/__serv` covers the whole origin. This was confirmed in Chromium and Firefox. Safari itself was not tested ([open question 3](#open-questions)).
- **No sign-out.** Basic auth has no reliable one, and a proxy's sign-in is the proxy's to end. The UI shows who is signed in and nothing more.

## Request flow

```mermaid
flowchart TD
  accTitle: Request flow, part 1: who is asking
  accDescr: A request is answered as a health check, refused with 401 or 403, or given a caller, who is a user by password, a user named by a proxy header or anonymous, before it reaches the route.
  reqIn["Request"] --> healthCheck{"Exact path<br/>/__serv/health?"}
  healthCheck -->|"yes"| healthNode["200 ok, no credentials asked"]
  healthCheck -->|"no"| peerCheck{"Proxy header from an<br/>untrusted peer?"}
  peerCheck -->|"yes"| deny403["403 auth_header_refused"]
  peerCheck -->|"no"| credCheck{"Authorization header?"}
  credCheck -->|"none"| namedCheck{"Proxy header<br/>with a value?"}
  credCheck -->|"valid"| userNode["Caller is that user,<br/>by password"]
  credCheck -->|"invalid"| deny401["401 unauthorized"]
  namedCheck -->|"no"| anonNode["Caller is anonymous"]
  namedCheck -->|"yes"| hostCheck{"IP address, localhost,<br/>or --allowed-hosts on?"}
  hostCheck -->|"no"| denyHost["403 host_not_allowed"]
  hostCheck -->|"one declared name"| proxiedNode["Caller is that user,<br/>by header"]
  hostCheck -->|"anything else"| deny403
  proxiedNode --> routeNode["Route works out<br/>the operation and path"]
  anonNode --> gateCheck{"Does any rule grant<br/>anyone anything?"}
  gateCheck -->|"no"| deny401
  gateCheck -->|"yes"| routeNode
  userNode --> routeNode
```

Once the caller is known, the route checks what that caller may do with the path.

```mermaid
flowchart TD
  accTitle: Request flow, part 2: what they may do
  accDescr: The rule is checked for the path as asked and again for the real location that safe_path resolves, and the handler runs only when both allow the operation, else the answer is 401 or 403.
  routeNode["Route works out<br/>the operation and path"]
  routeNode --> askedCheck{"Rule for the path<br/>as asked allows it?"}
  askedCheck -->|"no"| denyNode["401 if anonymous and users exist<br/>else 403"]
  askedCheck -->|"yes"| resolveNode["safe_path resolves the path"]
  resolveNode --> targetCheck{"Rule for the real<br/>location allows it?"}
  targetCheck -->|"no"| denyNode
  targetCheck -->|"yes"| doneNode["Handler runs"]
```

## Paths and symlinks

A request is checked twice: once against the path as asked, and once against where it really lands. Both must pass. This is what dufs does.

`path` in the config and `DIR` in flags are relative to the served root. `/people/bob` means `<root>/people/bob`. Rules match root-relative paths, after a `--path-prefix` is stripped, so with `--path-prefix /files` a rule for `/people/bob` covers `/files/people/bob`.

| Topic | Decision |
| --- | --- |
| Rule folders | Canonicalized at startup. Each must be an existing folder inside the root, with no symlink in any component of the path as written. A typo stops serv instead of leaving a folder under its parent's rule. A rule written through a link would only ever apply at the target, never through the path the admin wrote. |
| Path as asked | The decoded segments, checked before the filesystem is touched. |
| Real location | The canonical path from `safe_path::resolve`, relative to the canonical root. This also covers case-insensitive filesystems, where `/PRIVATE` and `/private` are one folder. |
| Symlink inside the root | The link's path and its target must both allow the operation. A link from a public folder into a private one doesn't open it. Delete and rename are the exception: they act on the link itself, so they are checked against the folder holding the link, not its target. |
| Symlink leaving the root | With `--follow-external-symlinks`, only the link's path is checked. The target has no path inside the root. A listing of such a folder reports only `read` in `can`, since writes there are refused. What that folder holds is still judged: a link back into the root shows only to a caller who can read its target. |
| Missing path | Checked through its deepest existing ancestor, so a 404 never reveals what exists inside a folder the caller can't read. So is any other path there that can't be resolved, such as one that runs on past a file or a broken link. |
| New entry | Checked against the canonical parent folder plus the new name. Writes never follow links out of the root, as today. |
| Check and open | A read opens the file at the real location that was checked, and a path that changes in between is not found. On Unix it is walked without following a link; on Windows the open handle must be at that path. |
| Files opened in place of the one asked | `index.html`, the `-e` extension, a `.br` or `.gz` sibling, sidecar subtitles, the `--spa` file and `404.html` are each checked at their own real location. If that check fails, serv acts as if the file weren't there. |
| Names in listings and search | A name shows when the caller has `read` on the folder holding it. A symlink shows only when the caller can also read its target. Opening it then needs both checks. `linkTarget` follows the same rule, so a target is only ever shown to a caller who can read it. This holds in a folder outside the root too, where a link back into the root shows only to a caller who can read its target. |
| Read filters | Every read filter (child folders in `list`, search hits, the `size` and `download` subtrees) is evaluated at the real location. A walker tracks the canonical base of each link it follows. With `/pub/link` pointing at `/shared`, `/pub/link/private` is checked as `/shared/private`. |
| Hard links | Can't be detected. A hard link in a public folder exposes the file. |
| Rules on files | Not supported. Rules are per folder ([open question 7](#open-questions)). |

### Several served folders

With [several or named PATHs](configuration.md#serve-several-folders), there is still one rule table and one check. The paths it speaks are virtual: `/<name>/<path inside that folder>`.

- **Rule paths.** `[[access]] path`, `--anonymous=DIR` and `--allow-*=DIR` start with a served folder's exact name. A first part that names none stops startup, with the names there are. The rest is checked inside that folder, as above.
- **`/`** is the rule for the top level and the default for every folder. The top level only lists the folders, so only `read` means anything there: every write at it is a 403, whatever the rule grants. Its listing holds the folders the caller can read.
- **A path is judged in the folder that really holds it.** The real location is named after that folder, so a same-named folder in another one doesn't match a rule, and a link can't borrow a more open rule. Each folder is confined on its own: a link into another served folder is an external link, refused without `--follow-external-symlinks`. With the flag, the rules, reserved trash and thumbnail cache of the folder it lands in apply. Writes never follow it. A read opens the real location that was checked, so the rules applied are those of the folder that holds the file it opens.
- **Overlap is refused at startup**, so no file has two virtual paths with two sets of rules.

## What each route checks

### Today's routes

| Route | Needs |
| --- | --- |
| `GET`, `HEAD` on a file, including `?hash` | `read`. |
| Folder page, `index.html`, `?view`, `?browse` | `read` on the folder. `index.html` also needs `read` at its own real location. A 401 here is what makes a shared private link prompt for sign-in. |
| `-e` extension, `.br` or `.gz` sibling | `read` at that file's real location, else the file asked for is served as if the other weren't there. |
| `--spa` file, `404.html` | `read` at that file's real location, else the built-in 404. |
| `-P` proxy fallback | `read` on the path as asked. |
| `list` | `read` on the folder. Child folders and links whose target the caller can't read are left out, judged at their real location. `parent` is `null` when the caller can't read the parent folder. |
| `search` | Never refused for its scope. Returns only the hits the caller can read, judged at their real location. A link hit is judged at the target the index recorded. When the caller can't read the scope folder, the answer comes from the rule table and the path as asked, without touching the disk, so it doesn't reveal whether the folder exists. A scope that is missing but sits below a link into a folder the caller can't read gets the same empty 200 as one that exists there, never 404. Size and date filters run after the read check, so they reveal nothing about entries the caller can't read. The index stays shared. |
| `size` | `read`. Subtrees the caller can't read are skipped. The 30-second cache is keyed by caller as well as path. |
| `download` | `read`. Subtrees the caller can't read are skipped, judged at their real location. |
| `meta`, `thumb`, `subtitles`, `vtt`, `zip/list`, `zip/entry` | `read` on the file. Sidecar subtitles also need `read` at their own real location. The thumbnail cache stays shared, since the check runs first. |
| `livereload` events | Each subscriber only gets changes under folders it can read. The filter sees every path in a debounced batch, not just the last. |
| `fs/upload` | `upload` on the target folder. `mkdir` on each folder it has to create. `onConflict=rename` needs nothing beyond `upload`: it never replaces or removes anything. `onConflict=overwrite` follows the `overwrite=1` rule: it is treated as off when the caller lacks `delete`, so an existing file gives 409 instead of being replaced. |
| `PUT` on a file's own path (`curl -T`) | The same as `fs/upload` with `path=/` and `name=<the path>`: `upload` on the target folder, `mkdir` on each folder it has to create, and `delete` to replace a file (`onConflict` defaults to `overwrite`, which acts as `fail` without `delete`). It also needs a caller **signed in by password**, even where a rule gives `anyone` `upload`. It exists only with a user who has a password, a rule that grants `upload`, no `-P` and a folder root. A path whose first decoded segment is `__serv` (or `dav` with `--webdav`) is refused with 403, for `fs/upload` too. See [write guards](#write-guards). |
| Resumable uploads ([#23](https://github.com/codemonkey800/serv/issues/23)): `PATCH`, `HEAD` and `DELETE` on `fs/upload` | The same as `fs/upload`: `upload` on the target folder, `mkdir` on each folder a `PATCH` has to create, and `delete` to replace a file (`onConflict` acts as `fail` without it). `HEAD` and `DELETE` check `upload` and the folder rules but create nothing and run no conflict check. All of it is checked before the body is read, and again when the last byte arrives. There is no new permission. A partial belongs to the caller who started it: two users, or a user and an anonymous caller, never share one. One name has the same partials however it signed in. |
| Resumable uploads on a file's own path: `PATCH /<path>`, `HEAD /<path>?upload` | The same as a `PUT` on a file's own path, with `onConflict` defaulting to `overwrite`: a caller **signed in by password**, even where a rule gives `anyone` `upload`, and the same door conditions. There is no `DELETE`: an unfinished upload expires after `--upload-expiry`. A first segment of `__serv` (or `dav` with `--webdav`) is refused as for `PUT`. |
| `fs/edit` | `edit` on the target folder, and nothing else: no `upload`, `delete` or `mkdir`. `onConflict=overwrite` replaces with `edit` alone. The name is one segment, so no folder is ever created. The body is UTF-8 text of at most 1 MiB (or `--max-upload`), and an existing target must be a regular file that is UTF-8 text of at most 1 MiB, else 409. The server enforces that, so `edit` alone is not an upload door. A replaced file keeps its permission bits. It is not the raw `PUT` door: `curl -T` still needs `upload`. See [the API's write routes](api.md#write-routes). |
| `fs/mkdir` | `mkdir` on the parent folder. |
| `fs/rename` | `rename` on the entry and on the folder holding it. For a symlink, the entry is the link. See [folders with rules](#operations-that-span-rules). |
| `fs/move` | The [move permissions below](#operations-that-span-rules) apply to the source and destination, as asked and at their real locations. A folder with a rule at or below it can't be moved (see [folders with rules](#operations-that-span-rules)). It respects `--no-dotfiles` and `--hide`: a hidden source, or a destination folder that is hidden or under a hidden folder, gives 404. |
| `fs/delete` | `delete` on the entry and on the folder holding it. For a symlink, the entry is the link. See [folders with rules](#operations-that-span-rules). |
| WebDAV reads ([#46](https://github.com/codemonkey800/serv/issues/46)): `PROPFIND`, `GET`, `HEAD` under `/dav` | `read`, with the same listing filter. |
| WebDAV `PUT` ([#103](https://github.com/codemonkey800/serv/issues/103)) | As the raw `PUT` door: `upload` on the target folder, and `delete` to replace a file. A caller who lacks either but holds `edit` there saves as `fs/edit` would (UTF-8 text of at most 1 MiB, an existing target that is editable text). It never creates folders, so no `mkdir`: a missing parent is 409. A `PUT` that carries the token of the caller's own lock may replace a zero-byte file with `upload` alone. |
| WebDAV `MKCOL`, `DELETE` | `mkdir` on the parent folder; `delete` on the entry and the folder holding it (recursive, as `fs/delete`). |
| WebDAV `MOVE` | The same permissions as `fs/move`, plus `delete` on a destination it replaces (`Overwrite: T`). A folder with a rule at or below it can't be moved. |
| WebDAV `COPY` | `read` on the source, `upload` on the folder of each destination file, `mkdir` for each destination folder, plus `delete` on a destination it replaces. Children the caller can't read are skipped without a mention. Nothing is followed through a symlink. |
| WebDAV `LOCK`, `UNLOCK`, `PROPPATCH` | Any write operation at the path or in the folder holding it; for a `Depth: infinity` lock on a folder, in the folder itself, since that lock blocks every write inside it. `PROPPATCH` also needs `read`, and `LOCK` on a missing path creates the file, so it needs `upload` (or `edit`) there. `LOCK` on an existing path needs no `read`. |
| WebDAV `OPTIONS` | Nothing beyond the gate. The answer lists verbs based on the grants at the path and its parent. For `MOVE` and `COPY`, it also considers grants in other rules because the destination can be anywhere. |
| `info`, `/__serv/assets/*`, `livereload.js`, `/__serv?login`, `/robots.txt` | Nothing beyond the gate. |
| `health` | Nothing. Answered before the gate, for the exact path only. |

- **WebDAV sign-in.** Most WebDAV clients send credentials only after a challenge. At a root anyone can read they would never get one, and the listing filter would hide private folders from them. So with `--webdav` and a user with a password, a request under `/dav` with no `Authorization` always gets 401 with the challenge. See [open question 14](#open-questions).
- **WebDAV writes need a password sign-in.** The write verbs are open only to a caller who is signed in by password and holds a write operation in some rule, even where a rule gives `anyone` `upload`, and even with no user defined and `--write` on localhost: WebDAV clients can't send `X-Serv-Write`, so the door that needs no header holds the stricter rule, as for the raw `PUT` door. Anyone else gets the 405 of a read-only mount. The guards are those of the raw `PUT` door (see [write guards](#write-guards)). The 401 under `/dav` once a user has a password ([open question 14](#open-questions)) is unchanged.
- **WebDAV locks aren't permissions.** A lock is a promise between cooperating WebDAV clients. It stops another user's write over `/dav`, which is a 423, but the `fs/*` routes and the raw `PUT` door ignore it.
- **A hidden folder can still hold a visible one.** If `/a` grants nothing and `/a/b` grants `read`, `/a` is left out of listings but `/a/b/` works by URL. The listing of `/a/b/` sends `parent: null`, so the UI shows no link up into `/a`.
- **Caching.** With `-c`, responses to requests that carried credentials send `private` in `Cache-Control`. RFC 9111 section 3.5 already stops a shared cache from reusing them, because serv never sends `public` or `s-maxage`. `private` makes that explicit. A request the proxy's header signed in carries no credentials for a cache to go by, so `private` is what keeps its files out of a shared cache. Anonymous responses are unchanged, so shared caches can still keep public files. No response needs `Vary` on the header: what depends on the caller is `private`, `no-cache` or `no-store`.
- **Background requests can prompt.** A same-origin `fetch` or image request that gets a 401 with a Basic challenge makes the browser show its login dialog. The listing and search filters above keep the UI from asking for what the caller can't read, and a 401 for a request that carries `X-Serv-UI: 1` or a `Sec-Fetch-Mode` other than `navigate` has no challenge, so only navigations prompt ([open question 13](#open-questions)).
- **Overwrite is decided up front.** `delete` is checked before the body arrives, but the replace happens once the upload is written. Treating `onConflict=overwrite` (and the older `overwrite=1`) as off keeps the atomic no-replace path for callers without `delete`.

### Planned features

| Feature | Needs |
| --- | --- |
| Move between rules ([#17](https://github.com/codemonkey800/serv/issues/17)) | Implemented for `fs/move` and WebDAV `MOVE` under [operations that span rules](#operations-that-span-rules). |
| Pastebin ([#19](https://github.com/codemonkey800/serv/issues/19)) | Built in the browser on `fs/upload` with `onConflict=rename`, so it needs `upload` only. It never replaces a file, so `delete` doesn't come into it. |
| Tar download ([#37](https://github.com/codemonkey800/serv/issues/37)) | `read`. |


## Operations that span rules

| Operation | Rule |
| --- | --- |
| Delete, rename or move a folder that has a rule at or below it | Always refused with 403, for every user, and nothing is changed. Rules are bound to paths. Moving the folder would silently drop its protection. Deleting it would make the next start fail its [startup check](#startup-checks), and a later rename into that name would put other content under the old rule. This is a lookup in the rule table, not a walk of the disk. |
| Delete a folder with no rule inside | `delete`, as for a file. The whole subtree is under one rule. |
| Move within one rule | `rename`. |
| Move between two rules | `read` and `delete` at the source. `upload` at the destination for a file or symlink, `mkdir` and `upload` for a folder. |

[`--trash`](write-mode.md#trash) changes no permission: a delete needs `delete` as before. The entry moves to `.serv-trash` whatever the rules at `/` say, and no caller can reach the trash through serv.

If either the requested paths or the real locations cross a rule boundary, the cross-rule permissions must hold at both locations. Moving across rules requires the same permissions as copying the entry and deleting the source. The request guard for both move routes accepts `rename` in any rule, or both `delete` and `upload`, which can come from different rules.

## What the model protects against

Rules decide who may do what through serv. They don't make a file safe to open.

| Threat | Covered | How |
| --- | --- | --- |
| A caller reads, lists or changes what no rule grants them | Yes | One check on every route, against the path as asked and the real location. |
| A caller learns what exists in a folder they can't read | Mostly | Checks use the path, and a missing path is checked through its deepest ancestor. A refusal still shows that a rule covers the path, and a drop box answers 409 for a taken name, or a numbered name with `onConflict=rename`. |
| Another site makes a visitor's browser write | Yes | Write guards 2 to 4, as today, for the API. A `PUT` on a file's own path has no header to check, so it needs a password sign-in, refuses a foreign `Origin` or a `Sec-Fetch-Site` that isn't `same-origin` or `none`, and never gets an approved CORS preflight. |
| A client sends the proxy's header itself | Yes | The header counts only from a peer in `--trusted-proxy`. From anyone else the request is a 403. |
| Another site makes a browser write with a proxy's sign-in | Yes | The API keeps write guards 2 to 4, and the doors with no `X-Serv-Write` refuse a header identity. |
| Anyone who can connect from a trusted address | No | To serv they are the proxy. `127.0.0.1` trusts every process on the machine, and `unix` every process that can open the socket. |
| A DNS-rebound page sends the proxy's header itself | Yes | The header is taken only under an IP address, `localhost` or, with `--allowed-hosts`, a listed name. A proxy has to pass the original `Host` on. |
| Another site reads with a proxy's sign-in | Yes | No response to a header identity carries an `Access-Control-*` header. |
| A folder is swapped for a link while a read is in flight | Yes | Reads open the checked real location without following a link (Unix), or verify the open handle (Windows). |
| Hard links | No | See [Paths and symlinks](#paths-and-symlinks). |
| Files outside the root with `--follow-external-symlinks` | No | Only the link's path is checked. |
| Uploaded active content | Yes, where a limited caller can upload | `Content-Security-Policy: sandbox` on raw files there. See below. |
| Password guessing | No | See [open question 10](#open-questions). |
| Credentials on the wire | No | Basic auth sends the password with every request. Beyond the local network, put serv behind a reverse proxy with TLS. |

### Uploaded active content

- **Raw files share the UI's origin.** A page uploaded by someone who only holds `upload`, such as a drop box visitor, or created with `edit` (a New file named `index.html`), could run with the sign-in of whoever opens it, whether cached basic credentials or the proxy's. Its API calls are same-origin, so they pass write guards 2 and 3, and guard 4 doesn't stop them: a password sign-in skips it, and a header identity passes it on an IP address or a listed hostname.
- **A folder page can serve a page on its own.** A full page load of `/dir/` serves an uploaded `index.html`.
- **So raw file responses get `Content-Security-Policy: sandbox`** under a folder where some caller holds `upload` or `edit` and either holds fewer than all six operations there, or holds fewer, in some rule, than a caller who can read there and so could open the page. That puts the page on an opaque origin with no scripts, like the viewer's iframe ([open question 12](#open-questions)).
- **Two limits keep this from breaking working setups:**
  - **No header when every caller has the same rights in every rule.** No rule names a user, and either every rule's `anyone` is empty or no rule's `users` adds to its `anyone`. Then an attacker gains nothing, and `serv --allow-upload` would otherwise stop scripts on every page it serves. A table where anonymous and signed-in callers differ in any rule (`/` = `users = all` next to `/drop` = `anyone = [read, upload]`) is not uniform.
  - **Holding every operation here is not enough.** A page planted in `/inbox` (`anyone = all`) is still sandboxed when `/` gives `users = all` and `anyone = read`: a signed-in user who opens it holds more at `/` than the anonymous uploader does.
  - **No header on types that can't run script as a page:** `image/*` except `image/svg+xml`, `audio/*`, `video/*`, `font/*` and `application/pdf` (Chrome won't show a PDF sent with `sandbox`).
- **Where it is sent:** every answer that carries a file's headers (200, 206, 304, `HEAD`), which covers `index.html` for a folder, the `-e` file, `.br` and `.gz` siblings, `?download` and WebDAV `GET`. Also the `--spa` file, `404.html` and `zip/entry`. Not `?hash` and not the UI shell. The rule at the path as asked or at the real location decides, so a link into a drop box doesn't get around it.
- **What it turns off:** scripts in those pages, so a site served from such a folder loses its JavaScript, and live reload there.

## Flags

Flags cover one shape: every user has the same rights, visitors may get read access, and each write operation may be limited to one folder. Anything where users differ needs the [config file](#config-file).

### New and changed flags

| Flag | Meaning | Issue |
| --- | --- | --- |
| `--auth <USER[:PASS]>` | Adds a user. Repeatable. `SERV_AUTH` takes one per line. `PASS` may be an Argon2id PHC string, `sha256:<hex>` or `sha512:<hex>`. A bare `USER` is a user without a password, with `--auth-header` only. | [#11](https://github.com/codemonkey800/serv/issues/11), [#12](https://github.com/codemonkey800/serv/issues/12), [#134](https://github.com/codemonkey800/serv/issues/134) |
| `--username`, `--password` | Shorthand for one `--auth`. `--password` may be a hash too. | [#12](https://github.com/codemonkey800/serv/issues/12) |
| `--hash-password[=SCHEME]` | Prints the hash of a password, `sha256` by default or `sha512`, and exits. Asks twice without echo on a terminal. When stdin is not a terminal it reads stdin to its end (not hidden), one line with one trailing newline allowed. Control characters are refused in both. The `SERV_*` variables are ignored. An action like `-v`: no variable, no config key. | [#12](https://github.com/codemonkey800/serv/issues/12) |
| `--auth-file <FILE>` | Adds users from a file, one `USER:PASS` per line, as `--auth` takes it. Blank lines and lines that start with `#` are skipped. A later `#` or space is part of the password. With `--auth-header`, a line may be a bare `USER`. `SERV_AUTH_FILE` and the `auth-file` config key work too, and the file is read once at startup. | [#13](https://github.com/codemonkey800/serv/issues/13) |
| `--auth-header <NAME>` | Takes the signed-in user's name from this request header, set by a reverse proxy. No default. Needs `--trusted-proxy`. `SERV_AUTH_HEADER` and the `auth-header` config key work too. See [a name from a trusted proxy](#a-name-from-a-trusted-proxy). | [#134](https://github.com/codemonkey800/serv/issues/134) |
| `--trusted-proxy <ADDR>` | A peer the header is believed from: an IP address, a CIDR range or `unix`. Repeatable and comma-separated. `SERV_TRUSTED_PROXY` and the `trusted-proxy` config key (a string or a list) work too. | [#134](https://github.com/codemonkey800/serv/issues/134) |
| `--allow-upload[=DIR]`, `--allow-mkdir[=DIR]`, `--allow-rename[=DIR]`, `--allow-delete[=DIR]` | Grants one write operation, everywhere or only under `DIR`. | [#14](https://github.com/codemonkey800/serv/issues/14), [#15](https://github.com/codemonkey800/serv/issues/15) |
| `--allow-edit[=DIR]` | Grants `edit`, everywhere or only under `DIR`. `SERV_ALLOW_EDIT` and the `allow-edit` config key work too. | [#24](https://github.com/codemonkey800/serv/issues/24) |
| `--write` | All five write operations everywhere, `edit` included since #24. | |
| `--anonymous[=DIR]` | Lets visitors who aren't signed in read, everywhere or only under `DIR`. Takes one folder, like the `--allow-*` switches, and can't be repeated: more folders need the config file. Needs at least one user. | [#16](https://github.com/codemonkey800/serv/issues/16) |
| `--unsafe-open-write` | Unchanged in spirit. See [startup checks](#startup-checks). | |

Optional values need `=`, like `--cors`, so `serv --allow-upload inbox` serves `inbox`. `DIR` is relative to the served root. With two or more PATHs on the command line, a bare `--anonymous` or `--allow-*` right before a PATH stops serv, because it would serve that folder too and apply the flag everywhere.

- **Empty `DIR`.** `--allow-upload=` (or `allow-upload = ""` in the file) stops serv, so an unset shell variable in `--allow-upload=$DIR` can't open uploads everywhere by accident.
- **`DIR` of `/`.** `/`, `.` and `./` are the root, the same as the bare flag.
- **Boolean words.** `=true`, `=1` and `=yes` are the bare flag, `=false` is off, as for every optional-value flag. A folder with such a name is written `./true`. The words are `true`, `t`, `yes`, `y`, `on` and `1` (on), and `false`, `f`, `no`, `n`, `off` and `0` (off), in any case. If an on word also names a folder in the served folder (`--allow-upload=yes` with a `yes` folder), serv stops at startup and points at `./yes`, rather than quietly allowing uploads everywhere.
- **Two flags on one folder.** `--allow-upload=inbox --allow-delete=inbox` merge into one rule for `/inbox`.
- **Plain text.** `DIR` isn't URL-encoded. `..`, and a Windows drive or `:` segment, stop serv.
- **The folder must exist** and be a folder inside the root, read from the served folder: `/tmp/site/inbox` means `<root>/tmp/site/inbox`, and the error for a missing folder names the path it looked up, and no component of `DIR` below the root can be a symlink. The rule is stored under the folder's canonical path.

### How flags become rules

The flags grant to a **default group**: `anyone` when no users are defined, `users` when at least one is.

1. The `/` rule gives the default group `read`, plus `--write` and every `--allow-*` given without a folder.
2. `--anonymous` adds `anyone = read` to the `/` rule.
3. Each folder named by a flag gets its own rule, shallowest first. It starts as a copy of the closest flag-built rule above it, then adds what the flag grants.

A flag given with a folder grants nothing at `/`. It can't be used together with config rules ([Config file](#config-file)).

### Existing commands

| Command | Rules | Change |
| --- | --- | --- |
| `serv` | `/`: anyone = read | None. |
| `serv --write` | `/`: anyone = all | None. |
| `serv --username u --password p` | `/`: users = read | None. `anyone` holds nothing, so the gate sends 401 on every route except `/__serv/health`. |
| `serv --username u --password p --write` | `/`: users = all | None. |

Two things do change for existing setups:

- **`Cache-Control` with a login and `-c`.** `serv --username u --password p -c 3600` sends `private, max-age=3600` instead of `max-age=3600`, because every request carries credentials. See [caching](#todays-routes).
- **Reserved usernames.** `--username anyone` and `--username users` used to work. They now stop serv. So do an empty name, a name with a control character, and a name with `:`: `--username ""` started with an empty name, and `--username a:b` started but nobody could sign in.

One more change is visible but isn't an access change:

- **Request log.** A signed-in request's log line gains the user's name after the IP: `[date] 10.0.0.2 alice "GET /a" "ua"`. Lines appear when serv answers, not when the request arrives. A request that isn't signed in is unchanged. Other formats (`--log-format`) name the user in `$remote_user`; see [logging](logging.md).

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

The config file ([#33](https://github.com/codemonkey800/serv/issues/33)) can write any rule. It is a TOML file, loaded with `--config FILE` or `SERV_CONFIG`. It has a key for every flag, the `[[user]]` list and the `[[access]]` rules ([#16](https://github.com/codemonkey800/serv/issues/16)). Passwords in the file can be plain text, Argon2id hashes or `sha256:` and `sha512:` hashes ([#12](https://github.com/codemonkey800/serv/issues/12)); in the `sha256:...` values below, `...` stands for the hex digits. [Config file](configuration.md#config-file) in the configuration reference covers the whole file.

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
path = "/people/bob"
allow = { bob = "all", alice = "all" }

# A blind drop box: anyone can add files through the API, only Alice sees them.
[[access]]
path = "/drop"
allow = { anyone = "upload", alice = "all" }
```

- **`path`** is relative to the served root, like `DIR` in flags.
- **A grant** is one operation, a list of them, or `write` or `all`.
- **Upgrading from five operations:** `all` now includes `edit`, so a grant spelled out as exactly `read`, `upload`, `mkdir`, `rename`, `delete` is no longer `all`. Such a user can't edit, their uploaded pages get `Content-Security-Policy: sandbox` (see [uploaded active content](#uploaded-active-content)) and the startup banner stops showing `all`. Add `edit`, or write `write` or `all`, to keep full rights.
- **Users** from `--auth`, `--auth-file` and the file are combined, in this order: the `--username` and `--password` pair, each `--auth` value, each auth file entry, each `[[user]]` entry. A name defined twice is an error.
- **A `[[user]]` may leave `password` out** with `auth-header`, for a user that only the proxy signs in.
- **Flags and rules on the same folder are an error.** If the file has a rule for `/`, then `--write`, `--allow-*` or `--anonymous` aimed at `/` stops serv with a message naming both. Silent precedence either way would hide a grant.
- **A flag with a folder can't be used with config rules.** `--allow-*=DIR` or `--anonymous=DIR` stops serv when the file has any `access` rule. A flag folder starts as a copy of the rule above it, so it could replace a stricter config rule for its subtree. With `/vault` locked to Alice, `--allow-upload=vault/in` would open `/vault/in` to every signed-in user. Write the rule in the file instead.
- **Flags without a folder and config rules combine.** When the file has no rule for `/`, the flags build it, and the file's rules sit below it, each complete on its own.

### The drop box

- **It works through the API only, for now.** Uploads go through `fs/upload`. `curl -T` ([#22](https://github.com/codemonkey800/serv/issues/22)) is for callers signed in by password only, so a visitor can't use it: a raw `PUT` without a password sign-in is a 401 even where a rule gives `anyone` `upload`. The browser UI can't use it: the folder page and `list` need `read`, so a visitor who opens `/drop/` gets a 401 and a login prompt. See [open question 11](#open-questions).
- **It needs `--unsafe-open-write` on the default addresses (`0.0.0.0` and `::`).** It grants `anyone` a write operation ([startup checks](#startup-checks)).
- **It needs an IP address or `localhost` in the URL.** Write guard 4 applies to every anonymous write, so a drop box reached by hostname fails unless the hostname is listed in `--allowed-hosts`, which passes since [#128](https://github.com/codemonkey800/serv/issues/128) ([write guards](#write-guards)).
- **It still answers 409** when a name is taken, so an uploader without `read` can learn that a name exists. With `onConflict=rename` the answer is a numbered name instead, which tells the uploader the same thing.

## Startup checks

serv refuses to start when:

| Condition | Reason |
| --- | --- |
| A rule's folder is missing, isn't a folder, or is outside the root | Likely a typo that would leave the real folder unprotected. |
| A rule's path has a symlink in any component | The rule would apply at the link's target, never through the path the admin wrote. |
| A rule names a user that isn't defined | Same. |
| Two rules resolve to the same folder | Ambiguous. |
| `--write`, `--allow-*` or `--anonymous` is aimed at `/` and the config file has a rule for `/` | Silent precedence would hide a grant. |
| A flag is given with `=DIR` and the config file has any `access` rule | The flag's rule copies the one above it and could replace a stricter config rule. |
| A username is empty, contains `:`, is reserved, or is defined twice | |
| The auth file can't be read, or, without `--auth-header`, a line has no `:` between the name and the password | The message names the file and the line, never the password. |
| A line of the auth file holds a carriage return | A bare `\r` (a CR-only line ending, or a last line with no `\n`) would become part of the password. The error names the file and line, never the entry. |
| The auth file defines no users | An emptied file would start serv without auth, the same accident as `SERV_AUTH=""`. |
| The auth file is inside the served folder | `/users.txt` would hand every password to any client, hashed or not. |
| `--anonymous` without any user | It would do nothing. |
| No user is defined and no rule grants `anyone` anything | Nobody could get in. |
| Any rule grants `anyone` a write operation on a non-loopback address, without `--unsafe-open-write` | Today's `--write` check, widened to the model. Config rules count, so the drop box example needs it. The message names the rule and the file when no flag is the cause. |
| PATH is a file and `--anonymous=DIR` is given | There is no folder to scope it to. The bare `--anonymous` is allowed. |
| PATH is a file and an `[[access]]` rule names any folder but `/` | There is no folder for it to cover. |
| PATH is a file and an `[[access]]` rule grants a write operation | Writes are already refused when PATH is a file. |
| `--auth-header` without `--trusted-proxy` | Any client could send the header and pick a name. |
| `--trusted-proxy` without `--auth-header` | It does nothing alone. |
| `--auth-header` isn't a header name, or is one [already in use](#a-name-from-a-trusted-proxy) | A user name there would be a silent misconfiguration. |
| A `--trusted-proxy` entry is a hostname or an IPv4-mapped address, has a prefix of 0 or one too wide, has host bits set, or is `unix` on a system without Unix sockets | It would trust more or less than what was meant, or nothing. For host bits the message gives the network. |
| `--auth-header` with no user defined | An undeclared name is refused, so the header could sign nobody in. |
| A user without a password, without `--auth-header` | That user could never sign in. |
| `unix` in `--trusted-proxy` with no `unix:` address | There is nothing to trust. |
| `--auth-header` with only `unix:` addresses, and no `unix` in `--trusted-proxy` | Nobody could ever be trusted. |

On Unix, serv also warns, once on stderr and even with `--silent`, when group or others can access the auth file (`mode & 0o077`). The warning is printed directly, so `RUST_LOG` can't hide it. It names the file and its mode and suggests `chmod 600`. It does not stop serv.

## API changes

### `/__serv/api/info`

```json
{ "auth": true, "user": "alice", "signIn": "/__serv?login", "writable": true }
```

| Field | Meaning |
| --- | --- |
| `auth` | Unchanged: at least one user is defined. |
| `user` | New. The signed-in name, from a password or the proxy's header, or `null`. |
| `signIn` | New. The sign-in URL when the caller is anonymous and some user has a password, else `null`. The UI shows a "Sign in" link when it is set. |
| `writable` | Now per caller: true when they hold any write operation in any rule. The UI uses it to decide whether to load the write code at all. |

### Listing

```json
{ "path": "/inbox/", "parent": "/", "can": ["read", "upload"], "writable": true, "entries": [] }
```

- **`can`** is new: the caller's operations in this folder. The UI shows upload, new folder, rename and delete from it. Viewers use the parent folder's listing.
- **`parent`** is `null` at the root, as today, and now also when the caller can't read the parent folder. The UI never links to a page that would prompt.
- **`entries`** leaves out child folders and links whose target the caller can't read.
- **`writable`** stays, as "any write operation in `can`".
- **Permissions vary by folder**, which is why they live on the listing and not on `info`.
- **The server is the authority.** A hidden button is a courtesy. A folder that has its own rule can still refuse a rename the listing suggested.

### Errors

| Code | Status | When |
| --- | --- | --- |
| `unauthorized` | 401 | Unchanged code. Now also sent when an anonymous caller lacks a permission and users are defined. |
| `forbidden` | 403 | Unchanged code. Now also sent when a rule refuses a signed-in caller. |
| `write_disabled` | 403 | Narrowed: no rule grants any write operation to anyone, or a write guard failed. |
| `auth_header_refused` | 403 | New. The proxy's header came from an untrusted peer, was sent more than once, isn't UTF-8, or names no declared user. |
| `host_not_allowed` | 403 | Unchanged code. Now also sent when the proxy's header comes under a hostname that DNS could rebind and `--allowed-hosts` doesn't list. |

### Write guards

The four guards in the [HTTP API reference](api.md) stay, in the same order, with two changes.

- **Guard 1** was "`--write` is on". It becomes "some rule grants a write operation", followed by the permission check for this caller and path.
- **Guard 4**, the DNS rebinding check, applied "without `--username`". It now applies to every request that isn't signed in by password, so an anonymous write needs an IP address or `localhost` in the URL. A header identity is held to the same rule by [the gate](#the-gate), on reads too. A password sign-in is safe, because browsers bind basic credentials to the hostname. Since [#128](https://github.com/codemonkey800/serv/issues/128), a hostname listed in `--allowed-hosts` passes too.

The raw `PUT` door ([#22](https://github.com/codemonkey800/serv/issues/22)) runs the same guards, with the header check swapped for two others:

- **No `X-Serv-Write`.** The header exists so that a form can't write and a cross-origin script needs a preflight that serv never approves. A `PUT` can't come from a form and is always preflighted cross-origin, so the method does that job.
- **A password sign-in, always.** An anonymous `PUT` is 401, with `--anonymous` and with an `anyone` rule too. Only a valid `Authorization: Basic` counts here. A name from the proxy's header doesn't ([#134](https://github.com/codemonkey800/serv/issues/134)): it is ambient, like a cookie, and gets the same 401. serv has no cookie or session of its own, and if one is added it must not count here either.
- **`Sec-Fetch-Site`.** When sent, it must be `same-origin` or `none`. A browser holding a cached Basic login replays it for any site, as it would a cookie, so `Origin` and `Sec-Fetch-Site` are what tell a page on another site from curl, which sends neither.
- **WebDAV's write verbs** run these guards too, with the same two swaps, and need a caller signed in by password who holds a write operation somewhere. They are a 405 otherwise.
- **Off** without a user who has a password, without a rule that grants `upload` (another write operation alone doesn't count, since every `PUT` would be a 403), with `-P` (a `PUT` on a missing path belongs to the proxy) and for a single-file root. Then the answer is the old 405.

## Where the code goes

| File | Change |
| --- | --- |
| `src/access/mod.rs` (new) | `Op` as a bit set, `Caller` (anonymous or a user), `Rule`, `Access`. `Access::rule_for(rel)` finds the closest rule, and `ops(caller, rel)` and `can(caller, rel, op)` read it. `ops_at(caller, asked, real)` is what both path checks allow, `ops_anywhere(caller)` is what the caller holds in any rule, and `has_rule_within(rel)` backs the pinned-folder check, which also compares the entry with each rule folder and its ancestors by file identity, so a wrong-case name on a case-insensitive filesystem can't slip past it. `Access::from_flags` and `from_flag_grants` build the rules from the flags, `Access::from_rules` builds them from config rules, and `parse_dir` reads a `DIR`. `Grants` holds `anyone`, `users` and per-user grants. `open_to_anyone()` backs the gate, `uniform_rights()` and `sandboxed(path)` back the sandbox header. Unit tests for every row of the flag tables above. |
| `src/access/rules.rs` (new) | `FileRule`, the `[[access]]` entry as the config file writes it, and how a grant (one word or a list) is read. |
| `src/access/filter.rs` (new) | `ReadFilter`, built by `Access::read_filter(caller)`: which folders one caller can read, asked per entry without allocating. Search, size, downloads and live reload use it. |
| `src/access/auth_file.rs` (new) | `AuthFile`: reads the entries of an auth file with their line numbers, drops a leading byte order mark and skips blank and `#` lines. `load` notes the mode when group or others can access the file. `Debug` never prints an entry. |
| `src/config.rs`, `src/config_file.rs`, `src/cli.rs` | Users, the new flags (`--anonymous`, `--auth-file`), the `[[access]]` key, and the startup checks. `has_auth()` becomes "any user is defined". |
| `src/layers/mod.rs`, `src/layers/log.rs` | The auth layer checks every user, applies the gate (and the `/dav` challenge), and puts the `Caller` in the request extensions. The log layer is outside the auth layer (only the `--header` layer is further out), so it puts a `CallerSlot` in the request extensions and the auth layer fills it when the caller is named. The `default` format is written when serv answers; every other format is written when the response ends, and both read the slot then, so the line names the user. The log layer lives in `log.rs`; see [logging](logging.md). |
| `src/state.rs` | `AppState` holds `Arc<Access>`, built once the root is canonical. |
| `src/safe_path.rs` | #15 added `rule_folder` (the startup check for a `DIR`), `Root::rel_of` (a canonical path made root-relative), `asked` (a request path as root-relative segments, with no disk access) and `real_of_new` (the real location of a path that may not exist yet, through its deepest existing ancestor). `Resolved` and the not-found error are unchanged: `PathError` is `Copy` and matched in dozens of places, so the real location is computed where it is needed, as `root.rel_of(&resolved.fs_path)` (`None` when the target is outside the root), and for a missing path through `real_of_new`. |
| `src/api/authz.rs` (new) | The one read check and the 401/403 answer. `Asker` is who is asking and whether a 401 carries the challenge. `resolve_read` checks the path as asked, then resolves it and checks the real location, and a missing path through its deepest ancestor. `resolve_quiet` is the same check for a file opened in place of the one asked. `child_readable` is the listing filter. `sandbox_for` decides the sandbox header. `src/api/mod.rs` lost `denied`: a refused write now goes through `authz::refuse` too. |
| `src/api/login.rs` (new) | `GET /__serv?login&next=`, and `safe_next`. |
| `src/api/*.rs`, `src/files/mod.rs`, `src/fallback.rs`, `src/dav/*` | Each handler calls `resolve_read` with its row from the table above. Every file opened in place of the one asked gets its own check. `pick_sibling` canonicalizes a `.br` or `.gz` sibling itself, without `safe_path::resolve`, so it needs one too. The WebDAV write verbs in `src/dav/` (`put.rs`, `mkcol.rs`, `delete.rs`, `mv.rs`, `copy.rs`, `lock.rs`, `proppatch.rs`) call `dav::door` for the guards and the signed-in rule, then the same `write::*` functions as the API, so the per-folder checks have one copy. `door::may_write_at`, `door::may_lock_at` and `dav::allowed` decide what `LOCK`, `PROPPATCH` and `OPTIONS` say from the rule table. |
| `src/api/list.rs`, `src/archive/download.rs` | The read filters, at the real location. The download walker tracks the canonical base of each link it follows. |
| `src/search/mod.rs` | The search and size filters. `build_index` records each link's real location, so the filter can run at query time. |
| `src/livereload/mod.rs` | The per-subscriber filter. `classify` keeps only the last path of a debounced batch, so the change must carry the whole batch. |
| `src/write/mod.rs`, `src/api/fs.rs` | #24: `edit` is the sixth `Op`. `fs/edit` buffers its small body (`EDIT_MAX_BYTES`, 1 MiB) and checks it is UTF-8, and shares the upload code: `prepare_edit` asks for `edit` in place of `upload`, refuses a name with `/`, and checks the existing target (`check_editable`: regular file, text, within the cap, no precompressed sibling). `finish_upload` gives the part file the replaced file's permission bits, and tries its owner and group (`kept_mode` clears the group bits when the group can't be kept). `fs/edit` runs `prepare_edit` before it reads the body. `info.maxEdit` is the cap. Per-operation checks, the pinned-folder rule, and `overwrite=1` falling back to no-replace without `delete`. Done in #14 and #15. `Ctx` in `src/write/mod.rs` holds the `Access` and the `Caller` and runs both path checks for each route. |
| `src/api/fs.rs`, `src/files/mod.rs`, `src/write/precond.rs` (new) | #22: `raw_put_on` decides whether the door exists, `put` is the handler and `files::handle` sends a `PUT` to it, and `place_upload` is the one code path both upload doors share. `guard` takes a `Door` to apply the raw door's checks. `precond.rs` holds `Preconditions`, parsed from the headers, and the evaluator for `If-Match`, `If-None-Match` and `If-Unmodified-Since`. |
| `src/banner.rs` | #15 added one write line per folder named by a flag, as written (it doesn't touch the disk), listing what the folder allows with the bare switches and the folders above it added in; a `DIR` of `.` or `/` is the plain line, and the "No auth is set" line shows when any write flag is on. Those lines are unchanged for flag-only setups. With `--anonymous` or `[[access]]` rules the banner prints the rule table (`Access:`, shallowest first, `nobody` for a rule that grants nothing) in their place, and a warning when a rule grants `anyone` a write operation. |
| `web/src` | `can` drives the write buttons, and `edit` gates Edit in the viewers and New file in the toolbar. A "Sign in" link and the signed-in name in the header. |
| `web/src/api/types.ts` | `user` and `signIn` on `info`, `can` on the listing, and a `parent` that can be `null` below the root. |
| `docs/api.md` | The new fields, the wider meaning of the error codes, guards 1 and 4, the listing and search filters, and `overwrite=1` without `delete`. |
| `README.md` | The comparison table, the line sending per-user permissions to dufs, and "Auth is one shared login" under Security and limits. |
| `src/trusted_proxy.rs` (new) | #134: `TrustedProxy` (a network or `unix`) with its parser, `Peer` (where a request came from), the `UnixPeer` marker and `trusts`. |
| `src/layers/auth_header.rs` (new) | #134: `AuthHeader`, the header's name with the trusted list, the names it refuses, and `claim`, what one request says through the header. |
| `src/layers/mod.rs`, `src/access/mod.rs`, `src/bind.rs` | #134: the gate is a `Gate` struct that follows [the table above](#the-gate). `Caller::Proxied` is a header identity, `Caller::by_password` is what the password-only doors ask, and a user may have no password. A Unix listener marks its requests with `UnixPeer`, so a socket peer and an unknown one differ. |
| `tests/auth_header*.rs` (new) | #134: the gate on a real server, the startup checks, the places that need a password, sockets, and writes. |
| `tests/access.rs`, `tests/security.rs`, `tests/rules/` (new) | `tests/rules/` is one test binary with a module per area (gate, login, info, files, fallback, list, search, media, download, dav, livereload, write, sandbox, security). One test per row of the route table, plus symlink, case and missing-path cases. The existing auth and write suites must pass unchanged, apart from the two [compatibility exceptions](#existing-commands). |
| `src/opened.rs` (new), `src/files/`, `src/archive/`, `src/thumbs/`, `src/media/`, `src/api/`, `src/write/folder/` | #188: `opened` is the one open for content reads, at the checked canonical path. File responses, `?hash`, zip browsing, folder downloads, thumbnails, metadata and subtitles go through it, with their headers and cache keys taken from the opened file. `write::folder` supplies the Unix folder handles and the Windows final-path call. |

Rule lookup is a scan over a handful of rules, longest first. No trie is needed.

## Which issue builds what

| Issue | Builds | Can skip for now |
| --- | --- | --- |
| [#11](https://github.com/codemonkey800/serv/issues/11) Multiple users | `--auth`, `Caller`, the all-users check, the name in the log. | Rules. Every user is in `users` and the `/` rule is the only one. |
| [#12](https://github.com/codemonkey800/serv/issues/12) Hashed passwords | How a password is verified, and `--hash-password`. Done. | The model doesn't care. |
| [#13](https://github.com/codemonkey800/serv/issues/13) Auth file | One more source of users. Done. | |
| [#14](https://github.com/codemonkey800/serv/issues/14) Write switches | `Op`, `--allow-*`, per-operation checks, `can` in the listing. | More than one rule. |
| [#15](https://github.com/codemonkey800/serv/issues/15) Subfolder limit | `=DIR`, rule lookup, both path checks for writes, and pinned folders. Done. | Read filters, which [#16](https://github.com/codemonkey800/serv/issues/16) built. |
| [#16](https://github.com/codemonkey800/serv/issues/16) Per-folder rules | `--anonymous`, the gate, the sign-in URL and UI, every read filter, the config `access` key and its startup checks, the rule table in the banner, and the sandbox header ([open question 12](#open-questions)). Done. | |
| [#33](https://github.com/codemonkey800/serv/issues/33) Config file | Loading the file, and the `user` key. Done. | |
| [#134](https://github.com/codemonkey800/serv/issues/134) Proxy header | `--auth-header`, `--trusted-proxy`, users without a password, and the password-only doors. Done. | |

## Open questions

Each has a recommendation, and every one is now decided. The design above follows them.

| # | Question | Recommendation | Why |
| --- | --- | --- | --- |
| 1 | Should a deeper rule replace the one above, or add to it? | Replace. | Each rule reads on its own, and a mistake locks out instead of letting in. The cost is naming the admin in every rule. |
| 2 | Basic auth or a session cookie? | Basic auth. | No server state, and curl, rclone and WebDAV work as is. A cookie would fix sign-out but adds sessions and a CSRF surface. |
| 3 | Does a challenge at `/__serv` make browsers send credentials on every path? | Yes. Tested in Chromium 160 and Firefox 162 (Playwright builds): after the sign-in URL, page loads, `fetch` and `<img>` all carried the credentials, with and without a `--path-prefix`. WebKit couldn't launch on the test host, and Safari itself was not tested. Check real Safari before a release note says it works there. | It follows from the basic auth spec. If a browser disagrees, the fallback is question 2's cookie. |
| 4 | Refuse with 401 or 403, or hide with 404? | 401 or 403. | A 404 would stop browsers prompting on a shared private link. The refusal reveals only that a rule exists. |
| 5 | Named groups? | Not yet. | `users` covers "anyone signed in". Groups can be added as one more kind of name without changing how rules resolve. |
| 6 | A flag that writes a full rule? | No. Config file only. | It needs a small language on the command line, with quoting problems for paths and passwords. dufs's `user:pass@/a:rw,/b` shows the cost. |
| 7 | Rules on single files? | No. Folders only. | Listings then need one check per folder, not per entry. |
| 8 | Is `--anonymous` the right name? | Yes, over `--public`. | `serv public` already means "serve the `public` folder", and `./public` is the default root. |
| 9 | Should `--write` take a folder too? | Not now. | The `--allow-*` switches cover it, and it is easy to add later. |
| 10 | Lockout or delay after wrong passwords? | Out of scope here. | It is about guessing, not about who may do what. Worth its own issue once hashed passwords land. |
| 11 | Should folders without `read` get a browser upload page? | Yes, as its own later issue. | A drop box works only through the API today, because the folder page and `list` need `read`. A page that only uploads needs its own route and UI. |
| 12 | How is an uploaded page kept from running as the person who opens it? | Decided, and built in #16. `Content-Security-Policy: sandbox` on raw file responses under any folder where `upload` is granted to someone who doesn't hold `all`, or who holds less in some rule than a caller who can read there, with two limits: none when every caller has the same rights in every rule, and none on `image/*` (except SVG), `audio/*`, `video/*`, `font/*` and `application/pdf`. | It puts the page on an opaque origin with no scripts, like the viewer's iframe, so it can't act with the viewer's credentials. Folders where only full-rights users upload still serve working sites, and `serv --allow-upload` keeps running scripts. Chrome won't show a PDF sent with `sandbox`. See [uploaded active content](#uploaded-active-content). |
| 13 | Should background requests from the UI get a 401 without `WWW-Authenticate`? | Decided, and built in #16. A 401 has no challenge when the request carries `X-Serv-UI: 1` (every request the UI makes) or a `Sec-Fetch-Mode` other than `navigate` (images, video, `EventSource`, which can't carry a custom header). curl, rclone and WebDAV clients send neither, so they still get it. Tested with question 3: in Chromium and Firefox a `fetch` and an `<img>` that got a 401 without a challenge showed no login dialog, and a navigation still prompted. Not tested: `EventSource`, `<video>`, an iframe navigation, and Safari. | A challenge on any same-origin request makes the browser show its login dialog. The listing and search filters remove the known cases, but a stale tab or a changed rule can still hit one. Both browsers send `Sec-Fetch-Mode` on every request (`navigate`, `cors`, `no-cors`), so the second signal also covers a stale tab's images. |
| 14 | How do WebDAV clients sign in when anyone may read? | Decided, and built in #16. With `--webdav` and at least one user, an anonymous request under `/dav` always gets 401 with the challenge, even when `anyone` can read. It is one condition in the gate. Read-write WebDAV ([#103](https://github.com/codemonkey800/serv/issues/103)) kept it: the write verbs need a signed-in caller anyway, so no write is anonymous. #134 narrowed it to servers where some user has a password, and to requests with no `Authorization`, header or not. | Most clients send credentials only after a challenge, and the listing filter hides private folders from them. The cost is that anonymous WebDAV stops once a user exists. |
| 15 | Can the proxy name someone serv doesn't know? | Decided, and built in #134. No. Every name is declared, with or without a password (a bare `USER` in `--auth`, or a `[[user]]` with no `password`). | A typo in a rule would no longer stop serv, and an identity provider's whole directory would become serv users. A bare `USER` was an error before, so giving it a meaning breaks nothing. |
| 16 | Ignore or refuse the header from an untrusted peer? | Decided, and built in #134. Refuse, with a 403. | Ignoring fails quietly: a wrong `--trusted-proxy` would turn every user anonymous, and a spoofer would keep the anonymous view. Neither choice can grant an identity. |
| 17 | Which wins, the header or `Authorization`? | Decided, and built in #134. `Authorization`. | A sent password would otherwise mean nothing, and it is the one way to use `curl -T` or WebDAV writes through a proxy that always sets the header. The cost is that a proxy with its own basic auth has to clear the header. |
| 18 | What is a trusted proxy on a Unix socket? | Decided, and built in #134. The word `unix` in `--trusted-proxy`. | One rule covers every listener: the header needs a named, trusted peer. |
| 19 | Should `--auth-header` require `--allowed-hosts`? | Decided, and built in #134. No, but without it the header is refused under any hostname that isn't an IP address or `localhost`, on reads too. | A server reached by address needs no list. A hostname that isn't listed could be an attacker's, rebound to serv, whose page sends the header itself. The usual proxy sign-ins (a cookie, basic auth, a client certificate) are tied to the hostname by the browser. A proxy that signs people in by network address isn't, so it has to pass the original `Host` on for the rule to judge. |

## Prior art

Read from each project's README in December 2026, not from running them. The dufs symlink check was also confirmed in its `src/auth.rs`.

| Topic | dufs | miniserve | This design |
| --- | --- | --- | --- |
| Users | `-a user:pass@/path:rw,/path2`. No name means anonymous: `-a @/`. | Repeatable `-a user:pass`, plus `--auth-file`. | Users and rules are separate. `--auth` only carries credentials. |
| Paths | Per user. With `/:rw,/dir1` the user is read-write at `/` and read-only under `/dir1`. | None for reading. | Per folder, shared by all users. The closest rule replaces. |
| Operations | Read-only or read-write per path, capped by global `--allow-upload`, `--allow-delete`, `--allow-search`, `--allow-archive`. | Global `-u [DIR]` upload, `-U` mkdir, `-R [DIR]` delete. | Six operations in every rule. `--allow-*[=DIR]` is the flag form. |
| Stricter subtrees | Deleting or moving a folder is refused when its subtree holds stricter paths. | Not applicable. | Deleting, renaming or moving a folder with a rule at or below it is always refused. |
| Symlinks | Checks the path and the link target, confirmed in its `src/auth.rs`. | Not applicable. | Both checks. Delete and rename act on the link itself. |
| Hashed passwords | sha-512 crypt (`$6$`). | `user:sha256:hex`, `user:sha512:hex`. | Argon2id PHC strings (salted, the default from `serv --hash-password`), plus `sha256:<hex>` and `sha512:<hex>`, in `--auth`, `--auth-file`, `--password`, `SERV_AUTH`, `SERV_PASSWORD` and the config file ([#12](https://github.com/codemonkey800/serv/issues/12), [#108](https://github.com/codemonkey800/serv/pull/108)). |

- [dufs](https://github.com/sigoden/dufs)
- [miniserve](https://github.com/svenstaro/miniserve)
- [RFC 7617: the basic authentication scheme](https://www.rfc-editor.org/rfc/rfc7617), section 2.2 on which paths reuse credentials
- [RFC 9111: HTTP caching](https://www.rfc-editor.org/rfc/rfc9111), section 3.5 on responses to requests with `Authorization`
