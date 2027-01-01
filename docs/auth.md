# Logins and permissions

serv uses HTTP basic auth, or takes the user's name from [a reverse proxy that already signs people in](#sign-in-through-a-reverse-proxy). This page covers how to add logins, how to keep passwords out of sight, and how to give people different rights per folder. The design behind it, with the reasons for each choice, is in the [access control design](access-control.md). Routes and error codes are in the [HTTP API reference](api.md).

## Contents

- [Logins](#logins)
- [Failed sign-in limits](#failed-sign-in-limits)
- [Where logins come from](#where-logins-come-from)
- [Sign in through a reverse proxy](#sign-in-through-a-reverse-proxy)
- [Hashed passwords](#hashed-passwords)
- [Usernames](#usernames)
- [Logins and the rest of serv](#logins-and-the-rest-of-serv)
- [Permissions](#permissions)
- [Rules in the config file](#rules-in-the-config-file)
- [What a caller without `read` sees](#what-a-caller-without-read-sees)
- [Drop box](#drop-box)
- [Limits of the rules](#limits-of-the-rules)
- [Keeping passwords safe](#keeping-passwords-safe)
- [Upgrading](#upgrading)

## Logins

Basic auth protects every route, including the API and WebDAV, except the [health check](configuration.md#health-check). With [`--anonymous`](#permissions) or an `[[access]]` rule that gives `anyone` something, visitors who aren't signed in can reach what the rules allow. Requests with invalid credentials are subject to the [failed sign-in limits](#failed-sign-in-limits). Add one login per person:

```sh
serv --auth alice:pw1 --auth bob:pw2 ~/share
```

To keep a password off the command line, hash it first:

```sh
serv --hash-password # asks for the password and prints an Argon2id hash
serv --auth 'alice:$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>' ~/share
```

To keep the logins in a file, which also keeps them out of the process list:

```sh
serv --auth-file ~/.config/serv/users ~/share
```

```text
# the team's logins
alice:pw1
bob:sha256:<hex>
```

By default every user can do what any other can, and a write switch limited to a folder with `--allow-upload=DIR` holds for every user. To give people different rights, see [Permissions](#permissions).

## Failed sign-in limits

The first ten failed sign-ins from a client address return 401. The tenth starts a one-second lockout. Each further failed sign-in after a lockout doubles the delay, up to five minutes. During a lockout, requests carrying an `Authorization` header get a JSON 429 with error code `too_many_attempts` and a `Retry-After` header in whole seconds. serv skips credential verification for those requests, and they leave the deadline unchanged. A successful sign-in clears the failure history, which also expires 15 minutes after the last failure. Requests without credentials can still use the routes open to anonymous callers.

When verification slots are full, a peer that needs a new slot gets JSON 503
`sign_in_busy` and can retry shortly. Locked-out peers still get 429 with their remaining delay.

A name from a [proxy's header](#sign-in-through-a-reverse-proxy) isn't a sign-in attempt, because there is no password to guess. It isn't counted and neither is a refused header, it doesn't clear the failure history, and it keeps working during a lockout.

serv uses the connection's IPv4 address or IPv6 /64 prefix and ignores `X-Forwarded-For` for this limit. Behind a reverse proxy, clients connecting through the same proxy address share a limit. A Unix socket has a single shared limit for all clients. Configure per-client rate limiting at the proxy.

## Where logins come from

- **`--auth USER:PASS`** adds a user. Repeat it for more. The name ends at the first `:`, so a password may hold more colons. `PASS` can be a [hash](#hashed-passwords).
- **`SERV_AUTH`** holds the same `USER:PASS` values, one per line, and keeps the passwords out of the process list. `--auth` on the command line replaces it.
- **`--auth-file FILE`** (or `SERV_AUTH_FILE`, or the `auth-file` config key) adds the users in a file, one `USER:PASS` per line, taken as `--auth` takes it.
  - Blank lines and lines that start with `#` are skipped. There are no inline comments and nothing is trimmed, so a `#` or a space later in a line is part of the password. A name that starts with `#` has to be given with `--auth`.
  - The file adds to `--auth`, the shorthand and `[[user]]` entries, and a name defined twice is an error.
  - A bad line is reported with the file and line number, never the password.
  - serv reads the file once at startup, so restart it after you edit the file.
  - A file with no users stops serv, and so does a file inside a served folder, where it would be downloadable. With `--follow-external-symlinks`, so does a path to the file that goes through a symlink in a served folder, wherever the link leads, even if a later `..` leaves it again.
  - On Unix, serv warns when group or others can access the file: run `chmod 600` on it.
- **`--username` and `--password`** are the shorthand for one user. They combine with `--auth`, and the shorthand user comes first. `SERV_USERNAME` and `SERV_PASSWORD` work too.
- **`[[user]]` entries** in a [config file](configuration.md#config-file) add more users. They combine with the flags.
- **Users without a password.** With [`--auth-header`](#sign-in-through-a-reverse-proxy), a bare `USER` in `--auth`, `SERV_AUTH` or the auth file, or a `[[user]]` entry with no `password`, adds a user whom only the proxy can sign in. Without `--auth-header` each of these stops serv, so a forgotten `:` is caught. With it, watch for that typo: a value with no `:` is read as a name. `USER:` is different, a user with an empty password. `--username` still needs `--password`.

An empty `SERV_USERNAME`, `SERV_PASSWORD`, `SERV_AUTH` or `SERV_AUTH_FILE` stops serv instead of starting without auth. See [Environment variables](configuration.md#environment-variables).

## Sign in through a reverse proxy

If a proxy in front of serv already signs people in, it can name the caller in a request header. The [permissions](#permissions) and the [request log](logging.md) then apply to that name, with no second password in serv.

```sh
serv -a 127.0.0.1 --auth-header X-Forwarded-User --trusted-proxy 127.0.0.1 \
  --allowed-hosts files.example.com --auth alice --auth bob ~/share
```

Put the hostname people visit in place of `files.example.com`, and have the proxy pass the `Host` header on: see [the hostname](#the-hostname).

It is off until you set both of these:

| Flag | Variable | Config key | Value |
| ---- | -------- | ---------- | ----- |
| `--auth-header <NAME>` | `SERV_AUTH_HEADER` | `auth-header` | The header your proxy puts the user's name in. There is no default |
| `--trusted-proxy <ADDR>` | `SERV_TRUSTED_PROXY` | `trusted-proxy` | Where the header is believed from: an IP address, a range like `10.0.0.0/8`, or `unix` for serv's [Unix socket](reverse-proxy.md#over-a-unix-socket). Repeat it, or separate entries with commas |

- **The proxy's address** is the other end of the connection. serv never reads it from `X-Forwarded-For`, and doesn't look up hostnames. A prefix of `0`, which would trust everyone, is refused, and so is an address with bits set past its prefix (`10.0.0.5/8`).
- **The header name** can't be one that HTTP, the browser or serv already uses, such as `Authorization`, `Cookie`, `Host` or `X-Forwarded-For`. serv stops at startup.
- **Only declared users.** serv never creates a user from the header. Declare each person with `--auth NAME`, a `NAME` line in `SERV_AUTH` or the auth file, or a `[[user]]` entry with no `password`. A user who has a password can be named by the header too.
- **The whole value is the name**, compared exactly and case-sensitively. serv doesn't split it at commas or decode it.

### What a name from the header can do

The proxy adds the header without the client asking, as a browser does with a cookie, so it doesn't open the doors that only a password may:

| | With the header alone |
| --- | --- |
| Browse, search and download, in the browser or the [API](api.md) | Yes, by the rules for that name |
| Upload, edit, rename and delete, in the browser or the API | Yes, by the rules. The [safety checks](write-mode.md#safety-checks) apply |
| `curl -T` and other `PUT` or `PATCH` uploads to a file's own path | No. They need a password: 401, or 405 when no user has one |
| [WebDAV](webdav.md) reads | Only when no user has a password. Otherwise `/dav/` asks for one |
| WebDAV writes and locks | No. They need a password |

### The hostname

serv takes the header only when the request's host is an IP address, `localhost`, a `*.localhost` name, or, with [`--allowed-hosts`](configuration.md#allowed-hosts), a listed name. Under any other name, a request with the header and no password gets a 403 `host_not_allowed`, a read as much as a write, whether or not the name is declared.

Without this rule, a web page could point its own DNS name at serv's address (DNS rebinding). Its requests would then be same-origin, so its script could send the header itself, naming anyone, and be believed: the browser runs on a trusted address, or reaches serv through a proxy that knows people by their connection.

- **List your public hostname** in `--allowed-hosts` when the proxy passes it on. Caddy does by default, and nginx does with `proxy_set_header Host $http_host;`.
- **Pass it on.** A proxy that replaces `Host` with serv's address hides from serv which name the browser used, so this rule can't protect you there.
- **Passwords don't need it.** A password sign-in, and a request without the header, work on any hostname unless `--allowed-hosts` is set, which refuses unlisted names to everyone.

### Other websites

A response to a name from the header carries no `Access-Control-*` header, whatever its status, preflights included. So another website's script can't read it, even with `--cors`. That matters with a proxy that knows people by their connection, such as Tailscale Serve: it adds the header to any site's plain `fetch`.

- **`-P` upstreams too.** serv removes the upstream's `Access-Control-*` headers from such a response, with or without `--cors`, because it can't tell whether the upstream allowed for a sign-in that any site's request picks up.
- **Everyone else is unchanged.** Anonymous visitors and password sign-ins get the CORS headers they got before.
- **`--header` is yours.** A header you add with [`--header`](configuration.md#custom-headers) is still sent, so don't add `Access-Control-Allow-Origin` that way here.

### Refused headers

These get a 403 with the error code `auth_header_refused`, and never the anonymous view. The [health check](configuration.md#health-check) still answers.

- **Not from a trusted proxy.** Any request that carries the header, even an empty one, and even with a valid `Authorization`.
- **Sent twice**, with no `Authorization`. A proxy that appends its header instead of replacing the client's would let the client's copy through, so serv picks neither.
- **Not a declared user**, or not valid UTF-8, with no `Authorization`.

An empty header from a trusted proxy is the same as none: the visitor gets what `anyone` may do, or a 401.

Under a hostname that [serv doesn't take the header on](#the-hostname), the last two get `host_not_allowed` instead.

serv warns the first time it refuses an untrusted address, naming the address, and the first time a proxy names an unknown user, naming the name. Later ones aren't logged.

### A password and the header together

From a trusted proxy, `Authorization` wins when the request has one. A valid password signs in that user, whatever the header says. A wrong one is a 401: serv doesn't fall back to the header. So a proxy that signs people in with its own Basic auth has to remove `Authorization` before serv sees it.

For nginx, Caddy, Traefik and others, and for what to check before you rely on this, see [Let the proxy sign people in](reverse-proxy.md#let-the-proxy-sign-people-in).

## Hashed passwords

Anywhere a password is accepted, you can give its Argon2id PHC string instead. Argon2id is recommended because it uses a salt and makes offline guesses more expensive. The legacy `sha256:<hex>` and `sha512:<hex>` forms still work, but they are unsalted and fast to guess offline. Using a hash keeps the password itself out of the shell history, the process list and the config file.

- **Where it works.** `--auth`, `SERV_AUTH`, the auth file, `--password`, `SERV_PASSWORD`, the `auth` and `password` config keys and `[[user]]` entries.
- **Case.** SHA hex digits and SHA scheme names are case-insensitive. Copy an Argon2id PHC string exactly as printed.
- **Making one.** `serv --hash-password` asks for the password twice without showing it, then prints a freshly salted Argon2id PHC string. `--hash-password=sha256` and `--hash-password=sha512` generate legacy hashes. `--hash-password` ignores the `SERV_*` variables.
- **Scripting it.** When stdin is not a terminal, serv reads it to its end instead. Nothing is hidden then, and the input is one line (one trailing newline is allowed). An empty password, a second line or input that isn't UTF-8 is an error. So is a control character, such as a tab, in either mode.
- **Quoting.** In shells and environment files that expand variables, single-quote the value or use the parser’s literal quoting syntax to preserve every `$`. For example, a shell assignment is `export SERV_AUTH='alice:$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>'`. In a serv auth file, put the PHC string directly after the username and colon.
- **Hash prefixes are reserved.** A password starting with `$argon2`, `sha256:` or `sha512:` must be a valid hash or serv refuses to start. Argon2id hashes must use version 19 and specify memory, time and parallelism costs within the supported limits. If your password starts with a hash prefix, store its hash.
- **Combined Argon2id cost is limited.** Each distinct profile (memory `m`, passes `t`, parallelism `p` and hash output length) counts once, regardless of how many users share it. serv adds up memory in KiB times passes across those profiles and refuses to start if the sum exceeds 524,288 KiB-passes (512 MiB-passes). The default `--hash-password` profile (`m=19456,t=2`) uses 38,912 KiB-passes, a small share of the limit. If you import hashes made with mixed settings, re-hash the passwords using one profile.

## Usernames

A name can't be empty, can't contain `:` or control characters (a newline, say), can't be `anyone` or `users`, can't be `sha256` or `sha512` in any case, and can only be defined once. So `--auth sha256:<hex>` with the `USER:` part left out is refused, not read as the user `sha256`. `anyone` and `users` name groups of callers in [rules](#rules-in-the-config-file). Reserved names are case-sensitive, so `Anyone` is allowed. serv checks names at startup and exits with an error that names the user, never the password. With [`--auth-header`](#sign-in-through-a-reverse-proxy), the value the proxy sends has to be one of these names.

## Logins and the rest of serv

- **Without a login.** When no user is defined, serv ignores the `Authorization` header.
- **The login isn't forwarded.** With a login defined, serv removes the `Authorization` header from a signed-in request before `-P` sends it upstream, so your users' passwords never reach the proxied app. With no login defined, the header goes through untouched, so an upstream's own bearer tokens still work.
- **The proxy's header is forwarded.** The [`--auth-header`](#sign-in-through-a-reverse-proxy) header goes on to a `-P` upstream as the trusted proxy sent it.
- **The request log shows who signed in**, by password or by the proxy's header. The name comes after the IP, when `--log-ip` is on. A request that isn't signed in, including a failed login, gets no name. Lines are written when serv answers, not when the request arrives. Other [log formats](logging.md) name the user in `$remote_user`, and are written when the response ends.

```text
[Tue Dec 01 2026 18:00:00 GMT+0000] 10.0.0.2 alice "GET /a.txt" "curl/8"
[Tue Dec 01 2026 18:00:01 GMT+0000] 10.0.0.2 "GET /a.txt" "curl/8"
```

## Permissions

Use `--anonymous` to let anyone look while only signed-in users change things:

```sh
serv --auth me:pw --write --anonymous ~/share
```

Visitors who aren't signed in can browse and read everywhere. `me` can also upload, create, rename, move and delete.

- **One public folder.** To open only one folder to visitors, give it with `=`: `--anonymous=pub` makes `/pub` public and keeps the rest behind the login. The folder is relative to the served folder (with [several folders](#several-folders), it starts with one's name), and the value needs the `=`, because `--anonymous pub` serves `pub` (with several folders, a bare `--anonymous` right before a path is [refused](configuration.md#flags-before-a-path)). `--anonymous` needs at least one user, and takes one folder.
- **What a visitor gets.** A visitor holds only what a rule grants `anyone`. `--anonymous` grants `read`. Without it, every route needs the login.
- **Sign in.** The header shows a **Sign in** link when you aren't signed in, and your name when you are. The link goes to `/__serv?login&next=/path`: the browser asks for a login, then lands on `next`. There is no sign-out: serv keeps no session, and the browser decides how long it remembers the login. Scripts and curl just send `-u me:pw` with any request. When no user has a password there is no link, and `/__serv?login` asks for no login: it is a 404, or a 401 with no challenge where the visitor may see nothing. With a name from a [proxy's header](#sign-in-through-a-reverse-proxy), the page header shows that name.

## Rules in the config file

For more than one folder, or more than one kind of person, write `[[access]]` rules in a [config file](configuration.md#config-file). Each rule is a folder and a table of grants:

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

| Part | What it is |
| ---- | ---------- |
| `path` | A folder, relative to the served folder, or with [several folders](#several-folders) starting with one's name. It must exist, and neither it nor any folder on the way can be a symlink |
| Operations | `read`, `upload`, `mkdir`, `rename`, `delete`, `edit`. `write` is the last five, and `all` is all six |
| A grant | One operation, or a list of them: `alice = ["read", "upload"]` |
| `anyone` | Everyone, including visitors who aren't signed in |
| `users` | Everyone who is signed in, by password or by the proxy's header |
| A user's name | That one user. It must be defined, or serv refuses to start |

With [`--auth-header`](#sign-in-through-a-reverse-proxy), a user can do without a password:

```toml
auth-header = "X-Forwarded-User"
trusted-proxy = "127.0.0.1"
allowed-hosts = ["files.example.com"]   # the hostname people visit

[[user]]
name = "alice"
password = "sha256:..."

[[user]]
name = "carol"   # no password: only the proxy can sign this user in

[[access]]
path = "/"
allow = { users = "read", alice = "all" }
```

- **The closest rule wins, whole.** A request is judged by the rule with the longest matching folder, and only that rule. A deeper rule doesn't add to the one above it, it replaces it. So name your admin in every rule: a rule that leaves `alice` out locks her out.
- **There is always a rule for `/`.** When the file has none, the flags build it: the default group gets `read`, `--write` and the `--allow-*` switches add their operations, and `--anonymous` adds `anyone = read`. A flag aimed at `/` and a `/` rule in the file is an error, and so is any flag with `=DIR` next to rules. Write that rule in the file.
- **Global flags cap rules.** `--hide`, `--no-dotfiles`, `-d false` and `--follow-external-symlinks` apply on top.
- **Mistakes stop serv.** A missing or symlinked folder, an undefined user, two rules on one folder, and a setup nobody could get into (no user, and no rule that gives `anyone` anything) are all startup errors. The banner prints the rule table.
- **Pinned folders.** A folder with a rule can't be renamed, moved or deleted, and neither can a folder that holds one, because the change would move the folder a rule covers. A rule's folder and every folder above it are pinned.

## Several folders

When serv serves [several folders](configuration.md#serve-several-folders), one set of users and one rule table cover them all. The folder in a rule, in `--anonymous=DIR` and in `--allow-*=DIR` starts with a served folder's exact name:

```toml
path = ["/srv/photos", "/srv/family"]

[[user]]
name = "alice"
password = "sha256:..."

[[user]]
name = "bob"
password = "sha256:..."

# The top level, and every folder without a rule of its own.
[[access]]
path = "/"
allow = { users = "read", alice = "all" }

# Only Alice.
[[access]]
path = "/family"
allow = { alice = "all" }
```

- **`/` is two things.** It is the rule for the top level, and the default for every folder. Nothing can be written at the top level, whatever its rule grants.
- **The top level needs `read`.** Its list shows only the folders the caller can read, so Bob sees `photos` here. Someone who can read one folder but has no `read` at `/` gets a 401 or 403 at `/`, and opens the folder by its own URL.
- **A wrong name stops serv.** The error lists the names there are, so a rule can't silently apply somewhere else.
- **No leaks across folders.** A rule on `/photos/private` says nothing about `/family/private`. A symlink from one folder into another, served only with `--follow-external-symlinks`, needs `read` both on the path as asked and on where it really is.

## What a caller without `read` sees

- **Left out.** A folder the caller can't read is missing from listings (the browser, `?raw`, `?simple` and WebDAV), search, folder sizes, folder downloads (zip, tar and tar.gz) and live reload. A symlink is judged at its target, wherever the link sits, so one in a folder outside the served folders that points back into a closed folder is left out too.
- **Refused when asked for directly.** The answer is 401 for a visitor when a login exists, and 403 for a signed-in user (one named by the proxy included), with a message like `read is not allowed at /private/s.txt`. It is never a 404, so a browser still prompts on a link someone shared. A file that doesn't exist in such a folder is refused the same way, so the answer reveals nothing.
- **Search.** Search never fails for its folder. It just returns no results for what the caller can't read.
- **Checked twice.** `read` is checked on the path as asked and on the real location, so a symlink from a public folder into a private one doesn't open it.
- **Caches.** With `-c`, a signed-in response gets `Cache-Control: private`, so a shared cache doesn't hand it to a visitor.
- **WebDAV always asks for a password once a user has one.** Clients mounting `/dav/` don't send credentials unasked, so a request under `/dav/` with no `Authorization` gets a 401 with a challenge, even when `anyone` can read, and even with a [proxy's header](#sign-in-through-a-reverse-proxy). After signing in, a rule's `read` decides what a client lists and reads.

## Drop box

Give `anyone` `upload` and nothing else, and visitors can put files in a folder without seeing what is there (`/drop` above). Three limits apply:

- **API only.** The folder page and the listing need `read`, so a visitor who opens `/drop/` gets a 401. Upload with `fs/upload`. `curl -T` needs a password, so it is not for visitors.
- **Off loopback, it needs `--unsafe-open-write`.** A rule that gives `anyone` a write operation counts as an open write, so on the default addresses serv refuses to start without it.
- **An IP address or `localhost` in the URL, or a hostname listed in [`--allowed-hosts`](configuration.md#allowed-hosts).** Writes that aren't signed in with a password are refused for any other host name, whatever the rule says.

A name that is taken answers 409, so a visitor can learn that a name exists. With `onConflict=rename` the answer is a numbered name, which tells them the same.

## Limits of the rules

- **Writable shares sandbox raw pages by default.** HTML, SVG and other potentially active raw documents receive `Content-Security-Policy: sandbox`. That blocks their scripts and gives the documents an isolated origin, protecting the file browser's saved upload state even for anonymous uploads. Inline images other than SVG, media, fonts and PDFs keep their regular rendering.
- **Trusted static sites.** Read-only shares serve pages normally. On writable shares with uniform rights, serving active pages requires explicit [`--trusted-static-site`](configuration.md#trusted-static-sites). With nonuniform rights, trusted mode still sandboxes a page where someone can upload, edit or rename with limited rights, including when someone who can open it holds more rights elsewhere. serv checks the URL path and its real location.
- **Rules cover serv, not the disk.** Rules decide who may do what through serv. Hard links, and the targets of symlinks that `--follow-external-symlinks` lets out of every served folder, aren't checked.

## Keeping passwords safe

- **A password given as a flag is visible in the process list.** `--auth` and `--password` show up in `ps` for anyone on the machine. Prefer `SERV_AUTH`, `SERV_PASSWORD` or `--auth-file` where you can, or give a [hash](#hashed-passwords) instead of the password.
- **Use a long random password with Argon2id.** Anyone who obtains a stored hash can try password guesses offline.
- **Basic auth over plain HTTP is clear text.** The password travels unencrypted with every authenticated request. When a user has a password and serv listens on a non-loopback TCP address without TLS, it logs a startup warning and includes it in the banner. This includes wildcard addresses such as `0.0.0.0` and `::`. Loopback-only and Unix-socket-only servers do not warn. You can use `--tls` or put a [TLS-terminating reverse proxy](reverse-proxy.md) in front of serv and keep the connection from the proxy to serv private.
- **Treat a config file with passwords as a secret.** See [Config file](configuration.md#config-file).

A [proxy's header](#sign-in-through-a-reverse-proxy) is only text, so it is as safe as the path from the proxy to serv:

- **The proxy must set or remove the header on every request**, replacing whatever the client sent. If it passes a client's copy through, anyone can pick a name.
- **Make the proxy the only way in.** Whoever connects from a trusted address is believed. `127.0.0.1` trusts every process on the machine.
- **List an address rather than a network** where you can.
- **With `unix`, the socket file's permissions are the only protection.** Any process that can open the socket can sign in as any declared user.
- **List your public hostname in [`--allowed-hosts`](configuration.md#allowed-hosts).** serv refuses the header under a hostname that isn't listed, which [stops DNS rebinding](#the-hostname).

## Upgrading

Check these when you upgrade from an older release. Three changes can stop a setup that worked:

- **`all` includes `edit`.** A grant spelled out as exactly `read`, `upload`, `mkdir`, `rename`, `delete` is not `all`: that user can't edit, and their uploaded pages are sandboxed. Add `edit`, or write `write` or `all`, to keep full rights.
- **Passwords that start with `$argon2`, `sha256:` or `sha512:`** are always read as a hash. Such a password used to work as plain text. Give its hash instead.
- **`anyone` and `users` are reserved.** `--username anyone` and `--username users` used to work. They now stop serv, because those names stand for groups of callers.

One change opens a setup instead:

- **Listed hostnames take writes that aren't signed in.** Older releases refused them at the hostnames in [`--allowed-hosts`](configuration.md#allowed-hosts) with 403 `write_disabled`. Now anyone who can reach serv there can make them. This affects you if a write flag with no login, or a rule, gives `anyone` a write operation, and serv is on a loopback or Unix-socket address or runs with `--unsafe-open-write`. For example, `serv -a 127.0.0.1 --write --allowed-hosts files.example.com` behind a proxy with no login now lets any visitor upload, overwrite and delete. To prevent that, put authentication in the proxy, or close the writes in serv. With flags, add a login or drop the write flag. With a rule, take the write operation away from `anyone`, because a login alone doesn't.
