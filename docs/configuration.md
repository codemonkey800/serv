# Configuration

Every setting is a flag, an environment variable and a config file key. This page is the full reference: the flags, the variables, the config file, the URLs serv answers, and the features that are one flag each.

## Contents

- [Examples](#examples)
- [Ports and addresses](#ports-and-addresses)
- [URLs](#urls)
- [Flags](#flags)
- [Environment variables](#environment-variables)
- [Config file](#config-file)
- [Precedence](#precedence)
- [Serve several folders](#serve-several-folders)
- [Serve one file](#serve-one-file)
- [Random route](#random-route)
- [Live reload](#live-reload)
- [Trusted static sites](#trusted-static-sites)
- [Allowed hosts](#allowed-hosts)
- [Custom headers](#custom-headers)
- [Health check](#health-check)
- [Shell completions and man page](#shell-completions-and-man-page)

Topics with their own page: [file browser](file-browser.md), [viewers](viewers.md), [write mode](write-mode.md), [logins and permissions](auth.md), [WebDAV](webdav.md), [reverse proxies and Unix sockets](reverse-proxy.md), [request logs](logging.md), [Docker](docker.md), [systemd](systemd.md) and the [JSON API](api.md).

## Examples

```sh
serv                                                  # serve ./public if it exists, else the current folder, on :8080
serv -p 0 .                                           # pick any free port; the banner prints it
serv ~/Pictures ~/Videos                              # several folders, at /Pictures/ and /Videos/
serv photos=/srv/pictures /srv/videos                 # the same, with a name for one of them
serv -a 127.0.0.1 -p 3000 dist                        # loopback only, port 3000
serv -a 127.0.0.1 -a ::1 dist                         # loopback only, IPv4 and IPv6
serv -a unix:/run/serv/serv.sock dist                 # a Unix socket, for a reverse proxy
serv dist --spa                                       # single-page app: unknown routes get index.html
serv -P http://localhost:5000 .                       # proxy anything that isn't a file
serv --live-reload site                               # reload open pages when files change
serv -a 127.0.0.1 --write ~/inbox                     # accept uploads, loopback only
serv --write --username me --password secret ~/share  # write mode on the LAN, with auth
serv --auth alice:pw1 --auth bob:pw2 ~/share          # two logins
serv --random-route ~/share                           # share under a random path
serv -S -C cert.pem -K key.pem .                      # HTTPS
serv --header 'X-Frame-Options: DENY' dist            # add a header to every response
serv --log-format json --log-file access.log dist     # JSON request log in a file
serv --config serv.toml                               # settings from a config file
curl 'http://127.0.0.1:8080/?simple'                  # list a folder from the shell
```

To keep a password out of the process list, set `SERV_PASSWORD` instead of `--password`, `SERV_AUTH` instead of `--auth`, or put the logins in a file with `--auth-file`. Each of them can hold a [hash](auth.md#hashed-passwords) instead of the password.

The [JSON API](api.md) works from scripts too. A folder URL requested with `Accept: application/json` returns its listing:

```sh
curl -H 'Accept: application/json' http://127.0.0.1:8080/
curl 'http://127.0.0.1:8080/__serv/api/search?q=invoice'
curl 'http://127.0.0.1:8080/__serv/download?path=/photos/&format=tar.gz' | tar xz
```

## Ports and addresses

- **Port.** When you don't give a port, serv tries 8080 and then each port up to 8100. If you do give one and it's busy, serv exits with an error. `-p 0` picks any free port.
- **Default addresses.** serv listens on `0.0.0.0` and `::`, every interface over IPv4 and IPv6. `::` is IPv6 only on every OS, so to get both families list both, as the default does. On a host without IPv6 the default runs on IPv4 alone. An address you list yourself that can't bind is an error.
- **Reach.** The default `::` can be reachable from outside your network if the machine has a global IPv6 address and no inbound firewall. `-a 0.0.0.0` gives IPv4 only, and `-a 127.0.0.1` keeps serv local.
- **Banner.** The banner lists a URL for every address serv listens on, IPv4 first, then IPv6. The QR code is for the first network URL, so you can open it on your phone. `--no-qr` leaves it out.

<p align="center">
  <img src="images/terminal.png" alt="serv's startup banner with local and network URLs and a QR code" width="600">
</p>

## URLs

| URL                 | Response |
| ------------------- | -------- |
| `/a/photo.jpg`      | The raw file, with Range, ETag and compression |
| `/a/photo.jpg?view` | The viewer for that file |
| `/a/`               | `index.html` if present, else the browser |
| `/a/?browse`        | The browser, even when `index.html` exists |
| `/a/?raw`           | A plain HTML listing of the folder, with no JavaScript |
| `/a/?simple`        | The names in the folder, one per line |
| `/a/file?download`  | The file as an attachment |
| `/a/file?hash`      | The file's SHA-256, as hex |
| `/dav/`             | The folder over [WebDAV](webdav.md), read-write for users who may write, with `--webdav` |

With [several folders](#serve-several-folders), `/` lists them, and each URL above works inside `/NAME/`.

When a path matches nothing, serv tries these in order: the `--spa` file, the `-P` proxy, a root `404.html`, and then its own 404 page. With several folders there is no `--spa` and no `404.html`, so it is the `-P` proxy, then serv's own page. serv's own login isn't forwarded to the proxy; see [Logins and the rest of serv](auth.md#logins-and-the-rest-of-serv).

With `--path-prefix /files`, every URL above lives under that prefix (`/files/a/photo.jpg`, `/files/dav/`) and anything outside it is a 404. See [Behind a reverse proxy](reverse-proxy.md).

## Flags

A flag with an optional value takes it only after `=`, as in `--spa=app.html`. That way `serv --spa dist` serves `dist`. With [several folders](#serve-several-folders), a bare `--anonymous` or `--allow-*` right before a path is [refused](#flags-before-a-path).

| Flag | What it does | Variable |
| --------------------------------- | ------------ | -------- |
| `[path]...`                       | Folder or file to serve. A file is served [alone](#serve-one-file), at `/` and at its name. Give several folders, each as `PATH` or `NAME=PATH`, to [serve them together](#serve-several-folders). Default `./public` if it exists, else `.` | `SERV_PATH` |
| `-p`, `--port <PORT>`             | Port. `0` picks a free one | `SERV_PORT` |
| `-a`, `--address <ADDR>`          | Address to bind. Repeat it, or separate addresses with commas, to listen on several. `unix:<path>` listens on a [Unix socket](reverse-proxy.md#over-a-unix-socket) (not on Windows). Default `0.0.0.0` and `::`, every interface over IPv4 and IPv6 | `SERV_ADDRESS` |
| `-d <BOOL>`                       | Show folder listings. Default `true` | `SERV_SHOW_DIR` |
| `-i <BOOL>`                       | Serve `index.html` for folders. Default `true` | `SERV_INDEX` |
| `-g`, `--gzip`                    | Serve a `.gz` sibling when the client accepts gzip | `SERV_GZIP` |
| `-b`, `--brotli`                  | Serve a `.br` sibling when the client accepts brotli | `SERV_BROTLI` |
| `--no-compress`                   | Turn off on-the-fly brotli and gzip compression | `SERV_NO_COMPRESS` |
| `-e`, `--ext <EXT>`               | Extension tried for extension-less paths. Default `html` | `SERV_EXT` |
| `-s`, `--silent`                  | No banner and no request log on the terminal. A `--log-file` is still written | `SERV_SILENT` |
| `--cors[=HEADERS]`                | Enable CORS, optionally with extra allowed headers. [Never for a name from `--auth-header`](auth.md#other-websites) | `SERV_CORS` |
| `--allowed-hosts <HOST>[,<HOST>...]` | Protect against DNS rebinding by allowing only literal IPs, localhost names, and [listed hostnames](#allowed-hosts). Writes that aren't signed in, and names from `--auth-header`, also work on the listed hostnames | `SERV_ALLOWED_HOSTS` |
| `--header <NAME: VALUE>`          | Add a [header](#custom-headers) to every response, like `--header 'X-Frame-Options: DENY'`. Repeat it for more. It never replaces a header serv sets | `SERV_HEADER` |
| `-o[=PATH]`                       | Open the browser after starting | `SERV_OPEN` |
| `-c <SECS>`                       | Cache-Control max-age. `-1` sends `no-store`. Unset sends `no-cache` with an ETag | `SERV_CACHE` |
| `-U`, `--utc`                     | Log dates in UTC | `SERV_UTC` |
| `--log-ip`                        | Log the client IP address in the default format. The other formats log it wherever they name `$remote_addr` | `SERV_LOG_IP` |
| `--log-format <FORMAT>`           | Request log format: `default`, `common`, `combined`, `json`, `off`, or a template like `'$remote_addr $uri $status'`. An empty value is `off`. See [logging](logging.md) | `SERV_LOG_FORMAT` |
| `--log-file <FILE>`               | Write the request log to this file instead of the terminal. Append only, no colour, no rotation. See [logging](logging.md) | `SERV_LOG_FILE` |
| `-P`, `--proxy <URL>`             | Proxy requests that resolve to nothing | `SERV_PROXY` |
| `--spa[=FILE]`                    | Serve this root file, default `index.html`, for unknown extension-less HTML requests | `SERV_SPA` |
| `--auth <USER[:PASS]>`            | Add a basic auth user. `PASS` can be an Argon2id, `sha256:` or `sha512:` hash. `USER` alone is a user without a password, for `--auth-header`. Repeat it for more users. See [logins](auth.md) | `SERV_AUTH` |
| `--auth-file <FILE>`              | Add basic auth users from a file, one `USER[:PASS]` per line | `SERV_AUTH_FILE` |
| `--auth-header <NAME>`            | [Take the user's name from this header](auth.md#sign-in-through-a-reverse-proxy), set by a reverse proxy that signs people in. Needs `--trusted-proxy`, and `--allowed-hosts` for a public hostname | `SERV_AUTH_HEADER` |
| `--trusted-proxy <ADDR>`          | Where `--auth-header` is believed from: an IP address, a range like `10.0.0.0/8`, or `unix`. Repeat it, or separate entries with commas | `SERV_TRUSTED_PROXY` |
| `--username <USER>`               | Basic auth user | `SERV_USERNAME` |
| `--password <PASS>`               | Basic auth password, or its Argon2id, `sha256:` or `sha512:` hash | `SERV_PASSWORD` |
| `--hash-password[=SCHEME]`        | Print the hash of a password, and exit. Asked for without echo on a terminal, else read from stdin (not hidden, one line). `SCHEME` is `argon2id` (default), `sha256` or `sha512` |  |
| `-S`, `--tls`, `--ssl`            | Serve HTTPS | `SERV_TLS` |
| `-C`, `--cert <FILE>`             | TLS certificate. Default `cert.pem` | `SERV_CERT` |
| `-K`, `--key <FILE>`              | TLS private key. Default `key.pem` | `SERV_KEY` |
| `-r`, `--robots[=TXT]`            | Serve `/robots.txt`, optionally with custom content | `SERV_ROBOTS` |
| `--no-dotfiles`                   | Hide and refuse dotfiles | `SERV_NO_DOTFILES` |
| `--hide <GLOBS>`                  | [Hide and refuse names](file-browser.md#hiding-names) matching these patterns, like `*.log,node_modules`. Repeat it, or separate patterns with commas | `SERV_HIDE` |
| `--mimetypes <FILE>`              | Extra MIME mappings in Apache `.types` format | `SERV_MIMETYPES` |
| `--trusted-static-site`           | [Allow raw pages to run script](#trusted-static-sites) on a writable share with trusted publishers | `SERV_TRUSTED_STATIC_SITE` |
| `--live-reload`                   | [Reload open pages](#live-reload) when files change | `SERV_LIVE_RELOAD` |
| `--write`                         | [Write mode](write-mode.md): all of upload, new folder, rename, move, delete, edit | `SERV_WRITE` |
| `--allow-upload[=DIR]`            | Allow uploading new files, everywhere or only under `DIR`. Replacing one also needs `--allow-delete` | `SERV_ALLOW_UPLOAD` |
| `--allow-mkdir[=DIR]`             | Allow new folders, including the ones an upload creates, everywhere or only under `DIR` | `SERV_ALLOW_MKDIR` |
| `--allow-rename[=DIR]`            | Allow renaming and moving files and folders, everywhere or only under `DIR` (a move needs it in both folders) | `SERV_ALLOW_RENAME` |
| `--allow-delete[=DIR]`            | Allow deleting files and folders, everywhere or only under `DIR` | `SERV_ALLOW_DELETE` |
| `--allow-edit[=DIR]`              | Allow editing text files and creating new ones in the browser, everywhere or only under `DIR`. Text only, up to 1 MiB | `SERV_ALLOW_EDIT` |
| `--anonymous[=DIR]`               | Let visitors who aren't signed in read, everywhere or only under `DIR`. Needs at least one user. See [permissions](auth.md#permissions) | `SERV_ANONYMOUS` |
| `--webdav`                        | Serve over [WebDAV](webdav.md) at `/dav/` too, read-write for users who may write        | `SERV_WEBDAV` |
| `--path-prefix <PREFIX>`          | Serve everything under this URL prefix, like `/files`. See [reverse proxy](reverse-proxy.md) | `SERV_PATH_PREFIX` |
| `--random-route`                  | Serve everything under a [random URL path](#random-route) that is new on every start | `SERV_RANDOM_ROUTE` |
| `--unsafe-open-write`             | Allow `--write` or any `--allow-*` flag on a non-loopback address without auth | `SERV_UNSAFE_OPEN_WRITE` |
| `--max-upload <SIZE>`             | Upload size limit, like `500M` or `2G`. Default unlimited | `SERV_MAX_UPLOAD` |
| `--upload-mode <OCTAL>`           | File mode for uploaded files, like `644`. Unix only. Default: the umask decides | `SERV_UPLOAD_MODE` |
| `--upload-expiry <DURATION>`      | How long an unfinished upload is kept for [resuming](write-mode.md#resumable-uploads), like `30m`, `24h` or `7d`. Default `24h` | `SERV_UPLOAD_EXPIRY` |
| `--trash`                         | A delete moves the entry to a hidden [trash folder](write-mode.md#trash) in the served folder (with several, the one that held it) instead of removing it. Unix only | `SERV_TRASH` |
| `--trash-expiry <DURATION>`       | How long the [trash](write-mode.md#trash) keeps a deleted item, like `12h` or `7d`. Default `30d` | `SERV_TRASH_EXPIRY` |
| `--follow-external-symlinks`      | Serve symlinks that point outside the root. With several folders, that includes a link from one into another | `SERV_FOLLOW_EXTERNAL_SYMLINKS` |
| `--cache-dir <DIR>`               | Thumbnail cache. Defaults to the OS cache folder plus `/serv`. If its real location is at or inside the served folder, serv hides it and any symlinks to it from reads, listings, search, folder downloads, live reload and WebDAV, and refuses writes to it. Folders that contain the cache cannot be renamed, moved or deleted. Above 512 MiB, a background task removes the oldest thumbnails by modification time until usage reaches about 80% of the cap. | `SERV_CACHE_DIR` |
| `--no-thumbs`                     | Turn off thumbnails | `SERV_NO_THUMBS` |
| `--no-readme`                     | Don't show a folder's [README](file-browser.md#readme-panel) below its listing | `SERV_NO_README` |
| `--title <TEXT>`                  | [Label for the share](file-browser.md#title), shown as the page title, in the browser's header and in the banner | `SERV_TITLE` |
| `--sort <KEY>`                    | [Order the file browser starts in](file-browser.md#default-sort): `name` (default), `size`, `date` or `kind` | `SERV_SORT` |
| `--order <ORDER>`                 | Direction of that order: `asc` or `desc`. Default: `asc` for `name` and `kind`, `desc` for `size` and `date` | `SERV_ORDER` |
| `--no-qr`                         | Don't print a QR code in the banner | `SERV_NO_QR` |
| `--config <FILE>`                 | Load settings from a [config file](#config-file) | `SERV_CONFIG` |
| `--completions <SHELL>`           | Print a [completion script](#shell-completions-and-man-page) and exit. `SHELL` is `bash`, `zsh`, `fish`, `elvish` or `powershell` |  |
| `--manpage`                       | Print the [man page](#shell-completions-and-man-page) (roff) and exit |  |
| `-v`, `--version`                 | Print the version |  |
| `-h`, `--help`                    | Print help |  |

With `--tls`, serv refuses to start if the private key (`-K`, `--key`, or
`SERV_KEY`) resolves to a file inside the served folder (any of them, when there
are several) or to the file being served in single-file mode. The check resolves symlinks. With
`--follow-external-symlinks` it also refuses a key path that goes through a symlink in a served
folder, wherever the link leads, even if a later `..` leaves it again. The public certificate
may be inside the served folder.

## Environment variables

Every flag except `-v`, `-h`, `--hash-password`, `--completions` and `--manpage` also reads a variable. The name is `SERV_` plus the flag name in capitals, with `-` as `_`. `--follow-external-symlinks` is `SERV_FOLLOW_EXTERNAL_SYMLINKS`. A short-only flag uses its field name, as the [flag table](#flags) shows.

```sh
SERV_PORT=3000 SERV_WRITE=1 SERV_USERNAME=me SERV_PASSWORD=secret SERV_PATH=~/share serv        # a one-liner
```

| Kind | Variable value | Example |
| ---- | -------------- | ------- |
| Value flag | The value, as written after the flag | `SERV_PORT=3000` |
| Switch | A boolean. `true` turns it on, `false` is the same as unset | `SERV_WRITE=1` |
| `-d` and `-i` | A boolean | `SERV_SHOW_DIR=false` |
| `[path]` | One `PATH` or `NAME=PATH` per line | `SERV_PATH=$'/srv/photos\nvids=/srv/videos'` |
| Optional value | A boolean, or the value. `true` is the bare flag | `SERV_SPA=true`, `SERV_SPA=app.html`, `SERV_ALLOW_UPLOAD=inbox` |
| `--auth` | One `USER:PASS`, or bare `USER`, per line | `SERV_AUTH=$'alice:pw1\nbob:pw2'` |
| `--header` | One `Name: value` per line | `SERV_HEADER=$'X-Frame-Options: DENY\nReferrer-Policy: no-referrer'` |
| `--address`, `--hide`, `--trusted-proxy` | Comma-separated | `SERV_ADDRESS=127.0.0.1,::1`, `SERV_HIDE='*.log,node_modules'` |

- **Booleans.** `true`, `false`, `1`, `0`, `yes`, `no`, `on`, `off`, `y`, `n`, `t` and `f`, in any case. Anything else stops serv with an error. For an `--allow-*` switch, a value like `yes` or `1` is the boolean, so a folder with such a name is written `./yes`; serv stops at startup if the folder exists and the plain word was used.
- **Optional values and `=`.** The boolean rule holds on the command line too, so `--spa=true` is the same as a bare `--spa`.
- **Empty is unset.** `SERV_PORT=` is the same as no variable at all, so `SERV_LOG_FORMAT=off` is how the environment turns the request log off. The exception is `SERV_USERNAME`, `SERV_PASSWORD`, `SERV_AUTH` and `SERV_AUTH_FILE`: when one is set but empty (and its flag isn't given), serv stops with an error instead of starting without auth. Unset it or give it a value.
- **Kubernetes and Docker links.** `SERV_PORT` collides with the variables Kubernetes and Docker links inject for a service. A Service named `serv` sets `SERV_PORT=tcp://10.0.0.1:80`, which isn't a port. Name the Service something other than `serv`, or set `enableServiceLinks: false` on the pod. The [Kubernetes section](docker.md#kubernetes) of the Docker guide has a complete Deployment.
- **systemd.** Set the variables in a drop-in for the `serv@.service` unit that the Linux packages ship. The [systemd guide](systemd.md) covers that, plus keeping passwords out of the unit and loading a config file.
- **Help.** `serv --help` lists the variable of every flag as `[env: SERV_…]`. It never prints their values.

## Config file

`serv --config serv.toml` (or `SERV_CONFIG=serv.toml`) loads settings from a TOML file. Every flag has a key, and users go in `[[user]]` tables.

```toml
port = 3000
write = true
no-dotfiles = true
cors = "Authorization"

[[user]]
name = "alice"
password = "pw1"

[[user]]
name = "bob"
password = "$argon2id$v=19$m=19456,t=2,p=1$FGtwg6GiEsfbZQbTn1c1uQ$Gu/HqWkqS4/IQAvfO1o65bqjslvMfe0y1S6yEx/c78k"
```

The key is the flag's name without the dashes in front, so `--no-dotfiles` is `no-dotfiles`. As with variables, a short-only flag uses its field name, as the flag table shows: `show-dir`, `index`, `open` and `cache`. The folder or file is `path`. There is no key for `--config`, `-v`, `-h`, `--hash-password`, `--completions` or `--manpage`.

| Kind | TOML value | Example |
| ---- | ---------- | ------- |
| Switch, `show-dir`, `index` | A boolean | `write = true` |
| `path` | A string, or a list of strings and `{ name, path }` tables | `path = "/srv/files"`, `path = ["/srv/videos", { name = "photos", path = "/srv/pictures" }]` |
| `port`, `cache` | An integer | `port = 3000` |
| Optional value (`cors`, `open`, `spa`, `robots`, `allow-upload`, `allow-mkdir`, `allow-rename`, `allow-delete`, `allow-edit`, `anonymous`) | A boolean, or a string. `true` is the bare flag | `spa = "app.html"`, `allow-upload = "inbox"` |
| `max-upload` | An integer (bytes), or a string | `max-upload = "500M"` |
| Everything else | A string | `path-prefix = "/files"` |
| `address`, `hide`, `trusted-proxy` | A string, or a list of strings | `address = ["127.0.0.1", "::1"]`, `hide = ["*.log", "node_modules"]` |
| `auth` | A list of strings | `auth = ["alice:pw1"]` |
| `allowed-hosts` | A list of hostnames | `allowed-hosts = ["files.example", "*.files.example"]` |
| `header` | A list of strings | `header = ["X-Frame-Options: DENY"]` |

- **Several folders.** A list in `path` [serves them together](#serve-several-folders). A table needs both keys, and it gives its folder that name. A string in the file is always a literal path, never split at `=`, so the file needs a table to name a folder. A table also makes a top level when it is the only entry. An empty list is an error.
- **Only `--config` or `SERV_CONFIG` loads a file.** serv never looks for `serv.toml` on its own.
- **Relative paths** in the file (`path`, `cert`, `key`, `mimetypes`, `cache-dir`, `auth-file`, `log-file`) are relative to the file's folder, not to where you start serv. `~` isn't expanded. The folder in `allow-upload = "inbox"` and its four siblings is the exception: it is relative to the served folder, as `--allow-upload=inbox` is. With several folders, it [starts with one's name](#serve-several-folders).
- **Mistakes stop serv.** An unknown key, a wrong type or a syntax error is an error with the file, line and column. It never prints the line itself or a password.
- **`upload-mode` is a string.** Write `upload-mode = "644"`. A bare number is refused, because TOML reads it as decimal.
- **`upload-expiry` is a string.** Write `upload-expiry = "12h"`. A bare number is refused.
- **`trash-expiry` is a string.** Write `trash-expiry = "30d"`. A bare number is refused.
- **Users without a password.** With `auth-header`, a `[[user]]` may leave `password` out. See [Sign in through a reverse proxy](auth.md#sign-in-through-a-reverse-proxy).
- **Put top-level keys before the first `[[user]]` or `[[access]]`.** TOML reads a key after either header as part of that table, so serv refuses it.
- **Passwords can be hashes.** A `password` or `auth` value can be an Argon2id, `sha256:` or `sha512:` [hash](auth.md#hashed-passwords), as `bob` is above.
- **Keep passwords out of the served folder.** Hashed or not, treat a file with passwords as a secret: keep it out of version control and out of the served folder. serv refuses to start when a file with `[[user]]`, `auth` or `password` is inside a folder it serves, even if a flag overrides those keys, and even if no user in it has a password. With `--follow-external-symlinks` it also refuses a path to such a file that goes through a symlink in a served folder, wherever the link leads, even if a later `..` leaves it again. Move the file out, give the passwords with `SERV_AUTH`, or move them to an `auth-file` outside the folder. A file with none of those can sit in the folder, but it is served like any other file, so `/serv.toml` is downloadable.
- **Access rules** go in `[[access]]` tables: a `path` and an `allow` table of grants, such as `allow = { anyone = "read", alice = "all" }`. `path` is relative to the served folder, like the `DIR` in `--allow-upload=DIR`, and with several folders it starts with one's name. They only work in a config file, and the flags `--allow-*=DIR` and `--anonymous=DIR` can't be combined with them. See [Rules in the config file](auth.md#rules-in-the-config-file).

## Precedence

A flag beats its variable, a variable beats the config file, and the file beats the default.

- **Switches.** A switch turned on by its variable or the file can't be turned off from the command line, because `--write=false` is rejected. Unset the variable instead. A switch the file turns on can be turned off with its variable (`SERV_WRITE=false`).
- **Optional values.** Optional-value flags (which include the five `--allow-*` switches and `--anonymous`), `-d` and `-i` can be turned off with `=false`, so `--allow-upload=false` turns off a variable's `SERV_ALLOW_UPLOAD=inbox`.
- **Lists.** `--auth` and `--header` on the command line replace the whole variable, and `SERV_HEADER` replaces the config file's `header` list.
- **Paths** are replaced as a whole too: any path on the command line replaces `SERV_PATH`, which replaces the file's `path`, names included.

## Serve several folders

Give serv more than one folder to serve them all from one process, under one address and one set of logins.

```sh
serv ~/Pictures ~/Videos /srv/docs
```

`/` becomes the top level, a read-only list of the folders, which are at `/Pictures/`, `/Videos/` and `/docs/`. Inside each one, things work as they do when serv serves that folder alone, with the differences below. The banner lists each name and its folder under `Roots:`, in the order given, in place of `Root:`.

The same folders from the environment or a config file:

```sh
SERV_PATH=$'/srv/videos\nphotos=/srv/pictures' serv
```

```toml
path = ["/srv/videos", { name = "photos", path = "/srv/pictures" }]
```

### Names

A folder is called by the last part of the path you typed, so a symlink is served under the link's name (and `.` under the real folder's name). Write `NAME=PATH` to give it another one:

```sh
serv photos=$HOME/Pictures backup=/mnt/backup/pictures
```

A single path with a name also gets a top level: `serv photos=$HOME/Pictures` serves it at `/photos/`. A single path without a name is served at `/`.

- **The `=`.** An argument that is an existing path stays a path, so a folder called `a=b` is served as before. If it could also be read as `NAME=PATH` with an existing path, serv refuses to start: write `./a=b` for the folder, or `a=./b` to name the folder `b`. Otherwise the text before the first `=` is the name, when it can be one. `./` in front always makes it a path.
- **`~` after the `=`.** serv doesn't expand it, and not every shell does, so write `$HOME`.
- **What a name can be.** One URL segment: 1 to 255 bytes of UTF-8, not `.` or `..`, with no `/`, `\` or control character (nor `:` on Windows).
- **Names serv needs.** serv refuses `__serv`, `dav` with `--webdav`, `robots.txt` with `--robots`, and a name that would be hidden: a dotfile with `--no-dotfiles`, a `--hide` match, `.serv-trash` or `.serv-upload-*.part`.
- **No two alike.** Two folders with the same name, or names that differ only in case or Unicode normalization, stop serv. It never adds a number for you: name one of them.
- **Exact match.** A URL must spell the name as it is: `/videos/` is a 404 for a folder called `Videos`.

### Which folders

- **Folders only.** A file among several paths, or a named file, stops serv. [Serve it alone](#serve-one-file).
- **No overlap.** serv refuses the same folder twice and a folder inside another one, after following symlinks. Otherwise one file would have two URLs with two sets of rules. On Unix, a bind mount of a served folder is caught too, but not a bind mount of a folder from deeper inside one.
- **Fixed at startup.** Restart serv to add or remove a folder.

### The top level

- **Read-only.** Nothing can be uploaded or made there, no folder can be renamed, moved or deleted, and nothing can be moved or copied into it, whatever the flags. These get a 403. A folder can still be copied from.
- **Permissions.** Listing `/` needs `read` at `/`, and shows only the folders the caller can read. With `-d false` it is a 404. See [rules](auth.md#several-folders).
- **Search, sizes and downloads** from the top cover every folder the caller can read. Downloading `/` gives one archive named `serv`, such as `serv.zip`, with a folder for each.
- **No files of its own.** There is no README, `index.html` or `404.html` at the top. Those inside a folder work there.
- **Links in pages.** A root-absolute link in a served page, such as `<img src="/logo.png">`, points at the top level, not at the page's folder.

[Moves between folders](write-mode.md#several-folders) work when both are on one filesystem and mount.

### Symlinks between folders

Each folder is confined on its own. A link from one served folder into another points outside its folder, so by default it is refused and left out of listings, search, downloads and WebDAV. With `--follow-external-symlinks` it is served, and the rules of the folder it lands in apply. Writes never follow it, with or without the flag.

### Flags

| Flag | With several folders |
| ---- | -------------------- |
| `--write`, `--allow-upload`, `--allow-mkdir`, `--allow-rename`, `--allow-delete`, `--allow-edit` | Work inside every folder, never at the top level. `=DIR` starts with a folder's name, as in `--allow-upload=photos` or `--allow-upload=photos/inbox` |
| `--anonymous=DIR`, `[[access]]` | The folder starts with a name. `/` is the rule for the top level and the default for every folder. A first part that is no folder's name stops serv |
| `--trash` | Each folder has its own `.serv-trash`, made at startup. serv won't start if it can't make one |
| `--webdav` | `/dav/` lists the folders, and `/dav/NAME/` is one of them. See [WebDAV](webdav.md#several-folders) |
| `--spa` | serv refuses to start: a fallback file belongs to one folder |
| `-P` | Gets every miss, including a path under a name that is no folder |
| `-d`, `-i`, `-g`, `-b`, `-e` | Work on paths inside each folder. `-d false` covers the top level too |
| `--no-dotfiles`, `--hide` | Apply in every folder. serv refuses to start if they would hide a folder's name |
| `--live-reload` | Watches every folder |
| `--cache-dir` | One cache for all. When it is inside a served folder, it is hidden in that folder |
| `--log-file`, `--auth-file`, `-K`, a config file with passwords | Refused inside any served folder |
| `--auth`, `-S`, `--title`, `--path-prefix`, `--random-route`, `-o` | Work as usual |

### Flags before a path

With two or more paths on the command line, serv refuses to start when `--anonymous`, `--allow-upload`, `--allow-mkdir`, `--allow-rename`, `--allow-delete` or `--allow-edit` stands without `=DIR` right before one of them:

```sh
serv site --anonymous pub --auth me:pw   # refused
```

It reads like anonymous access to `pub` only, but would serve both folders and let anyone read both. Say which you mean:

```sh
serv site pub --anonymous=pub --auth me:pw   # visitors read pub alone
serv site pub --anonymous --auth me:pw       # visitors read both
```

For one folder give the flag `=DIR`, and for all of them put it after the last path. A flag followed by another option or by `--` is fine too. With one path, `serv --allow-upload ~/inbox` works as it always has, and `--write`, which takes no folder, goes anywhere.

## Serve one file

Give serv a file instead of a folder to share just that file. Nothing else in its folder can be reached.

```sh
serv report.pdf
```

| URL                    | Response |
| ---------------------- | -------- |
| `/`                    | The file's raw bytes, with Range, ETag and compression |
| `/report.pdf`          | The same response |
| `/report.pdf?view`     | The file's viewer, with no file browser or search |
| `/?view`               | A redirect to `/report.pdf?view` for a browser |
| `/report.pdf?download` | The file as an attachment |
| `/report.pdf?hash`     | The file's SHA-256, as hex |

- **Banner.** It shows `File:` with the path in place of `Root:`, and a `Viewer:` line with the viewer URL. `Local:`, `Network:` and the QR code stay the root URL, which is the file, so scanning the code downloads or opens it.
- **The name.** The name in the URL is the last part of the path you typed, so a symlink is served under the link's name. Names are matched exactly, with the same case.
- **Everything else is a 404**, whichever way it's asked for: raw paths, listings, search, folder downloads, thumbnails, metadata, subtitles, `?hash`, the `404.html` and `.gz` or `.br` siblings, and `/dav/`.
- **Zip files.** A zip file still opens in its viewer, and you can browse its entries.
- **Swaps.** If the file is replaced by a symlink while serv runs, it answers 404 too, so a swap can't lead out of the share.
- **Links.** A link in a Markdown file that points at another file or folder opens a page saying serv shares only this file, with a link back to it.

How other flags behave with a file:

| Flag | With a file |
| ---- | ----------- |
| `--write`, `--allow-upload`, `--allow-mkdir`, `--allow-rename`, `--allow-delete`, `--allow-edit`, with or without `=DIR` | serv refuses to start. An upload would add files to the folder, editing would change the one you share, and renaming, moving or deleting the file would end the share |
| `--anonymous=DIR`, an `[[access]]` rule for any folder but `/`, and a rule that grants a write operation | serv refuses to start. There is no folder to scope to, and writes are refused already. A bare `--anonymous` works |
| `--webdav` | serv refuses to start, because a WebDAV mount is a folder |
| `--trash` | serv refuses to start, because there is no folder to hold a trash |
| `--spa` | serv refuses to start, because there is no other file to fall back to |
| `-d`, `-i` | No effect. There are no listings or folders |
| `-g`, `-b` | The `.gz` and `.br` siblings are never used, because they are other files. Compression on the fly still applies |
| `--no-dotfiles`, `--hide` | serv refuses to start if they would hide the file's name (a dotfile with `--no-dotfiles`, or a name a `--hide` pattern matches). Otherwise no effect, since there is nothing else to hide |
| `--follow-external-symlinks` | No effect. You named the file, so it is served even when it is a symlink |
| `-a unix:<path>` | Works as usual. With only Unix sockets the banner shows `File:` and `Socket:`, and no `Viewer:` line, since there is no URL to build it from |
| `-e`, `-P`, `--live-reload`, `--path-prefix`, `--random-route`, `--auth`, `-S` | Work as usual. `--live-reload` watches only that file, `-e` maps `/page` to `page.html`, and with `--path-prefix /files` the file is at `/files/` and `/files/report.pdf` |

## Random route

`--random-route` serves everything under a random URL path that is new on every start, so you can share a link that nobody can guess:

```sh
serv --random-route ~/share
```

```text
serv v0.3.0
  Root:     /home/me/share
  Local:    http://127.0.0.1:8080/3f9a1c0e5b7d48a2c6e1f0b9d8a7c6e5/
  Network:  http://192.168.1.5:8080/3f9a1c0e5b7d48a2c6e1f0b9d8a7c6e5/
  Route:    /3f9a1c0e5b7d48a2c6e1f0b9d8a7c6e5/ (random, new on every start)
```

The banner URLs, the QR code and `-o` carry the route. Every other path is a 404, the same one a path outside `--path-prefix` gets, with nothing that points to the route.

- **How the route is made.** It is 128 bits from the operating system's random source, written as 32 hex digits. It is never saved, so restarting serv ends the old link.
- **With `--path-prefix`.** The route goes under the prefix: with `--path-prefix /files` the files are at `/files/<route>/`, and `/files` and `/files/` are 404s. See [Behind a reverse proxy](reverse-proxy.md).
- **It is not a login.** The secret is part of the URL, so it ends up in browser history and bookmarks, in a proxy's request log (serv's own log writes the route as `***`), in the `Referer` header when a page links elsewhere, and with anyone the link is forwarded to. Over plain HTTP, anyone on the network can read it; use `--tls` or an HTTPS proxy. For anything that matters use `--auth`; the two work together. Write mode on the network still needs a login or `--unsafe-open-write`.
- **Health check.** The [health check](#health-check) moves under the route.
- **`--robots`** has no effect, since `/robots.txt` ends up under the route (as with `--path-prefix`).
- **`-P`.** A `-P` upstream gets the whole mount, route included, in `X-Forwarded-Prefix`.
- **`--silent`** is refused, because the banner is the only place the route is shown. With only Unix sockets the banner has no URL, so read the `Route:` line.
- **Config file.** `random-route = true` works in the config file, and the file never holds the route itself.

## Live reload

`--live-reload` watches the served folders, or the served file, and tells open pages about changes over Server-Sent Events. serv adds a small script to every HTML page it serves.

- **CSS in place.** When only `.css` files change, stylesheets reload in place. Any other change reloads the page.
- **Batched.** Changes are batched for 100 ms, so a build that writes many files causes one reload.
- **Hidden names.** Changes to names hidden by `--hide`, or to dotfiles with `--no-dotfiles`, cause no reload.

## Trusted static sites

Read-only sites serve HTML and SVG with their usual script behavior. On a writable share,
serv sends potentially active raw pages with `Content-Security-Policy: sandbox`. That blocks
scripts, including live reload, and keeps the raw page away from the file browser's saved
upload state. This applies when all writers have the same permissions, including anonymous
uploads. The file browser, upload resume and inline media still work.

For a site whose files can be changed only by trusted publishers, use
`--trusted-static-site` (`SERV_TRUSTED_STATIC_SITE=1` or `trusted-static-site = true` in TOML).
For example, a loopback development site with an editor and live reload can use:

```sh
serv -a 127.0.0.1 --write --max-upload 500M --trusted-static-site --live-reload ./site
```

Only enable this when you trust every writer to run script on the site's origin, including any
application served at another path on that origin. Opening a raw page gives its script access to
the signed-in browser session and to upload resume state on that origin. The HTML viewer still
uses its sandboxed frame. Folders where [limited writers can plant pages](auth.md#limits-of-the-rules)
keep the stricter sandbox even with this flag.

## Allowed hosts

Set `--allowed-hosts 'files.example,*.files.example'` to enable the Host check. Hostnames match
case-insensitively, and serv ignores the request port and an optional final DNS dot. A wildcard
matches subdomains at any depth and excludes the apex.
IP literals, `localhost` and subdomains of `localhost` always pass the check. When enabled, a
missing host or a host outside the allowlist receives HTTP 403. A config file with
`allowed-hosts = []` enables the check with only the built-in hosts.

**Writes without a login.** Without `--allowed-hosts`, a write that isn't signed in works only through
an IP address, `localhost` or a `*.localhost` name, which blocks DNS rebinding. With the flag, it also
works on the listed hostnames, because serv has already refused every other name with 403
`host_not_allowed`. That covers a proxy that does its own authentication, with no logins in serv:

```sh
serv -a 127.0.0.1 --allow-upload --allowed-hosts files.example.com
```

**Names from a proxy.** A request signed in by [`--auth-header`](auth.md#sign-in-through-a-reverse-proxy) follows the same host rule, reads included, because a DNS-rebound page can send the header itself. Under any other hostname it is a 403 `host_not_allowed`, so list your public hostname with the flag ([why](auth.md#the-hostname)).

Older releases refused writes that aren't signed in at listed hostnames. If you already use the flag, see [Upgrading](auth.md#upgrading).

- **A wildcard trusts every subdomain.** `*.example.com` lets these writes through on any subdomain of
  `example.com`. List exact names unless you control every subdomain and its DNS.
- **serv doesn't check who is asking.** Anyone who can reach serv at a listed name can use the write
  operations open to `anyone`. Behind a reverse proxy with no serv logins, the proxy's authentication
  is the only login.
- **The rest is unchanged.** Writes still need the `X-Serv-Write: 1` header, and an `Origin` that is
  sent must match the host. A non-loopback address still needs a login or `--unsafe-open-write` to
  start (loopback and a Unix socket count as local). `curl -T` and WebDAV writes still need a login.
- **An empty list adds nothing.** `allowed-hosts = []` lists no names.

## Custom headers

`--header 'Name: value'` adds a header to every response. Repeat it for more:

```sh
serv --header 'X-Frame-Options: DENY' --header 'Referrer-Policy: no-referrer'
```

The headers go on every response serv sends: files, the file browser and its assets, the JSON API, WebDAV, and also errors (401, 403, 404, 405), redirects, `304 Not Modified` and responses from a `-P` upstream.

- **A custom header never replaces one the response already has.** The check is per response and per name: if the response already carries a header of that name (in any case), serv adds none of your values for that name. So serv's own security headers, its CORS headers and its `Cache-Control` can't be weakened by accident. A response to a name from a proxy's header has [no CORS headers of serv's](auth.md#other-websites), so a custom one does land there. Two cases come up often:
  - A custom `Content-Security-Policy` covers your files, but the file browser's own pages keep serv's policy.
  - Set `Cache-Control` with `-c`. A custom one only lands on responses where serv sends none. The JSON API (and its errors) always sends `Cache-Control: no-store`, so a custom one never makes a folder listing stale.
- **The same name twice sends both values**, as separate header lines in the order given, on every response where serv doesn't set that name. Use it for two `Content-Security-Policy` policies or two `Link` headers.
- **Format.** Split at the first `:`, so a value keeps its own colons and commas (`--header 'Cache-Control: no-cache, no-store'`). Spaces around the name and the value are trimmed. The name must be a valid HTTP header name. The value can't be empty and must be printable ASCII.
- **Some names are refused**: `Connection`, `Keep-Alive`, `Proxy-Connection`, `Proxy-Authenticate`, `Proxy-Authorization`, `TE`, `Trailer`, `Transfer-Encoding`, `Upgrade`, `Content-Length`, `Content-Encoding`, `Content-Range` and `Date`. The first nine describe one connection (serv says `describes one connection and can't be set`), and the rest say how the body is read or are written by the server for each response (`serv writes it for each response`), so no fixed value is right.
- **A bad header stops serv at startup**, with an error that names the flag (or the config key and file) and which value it is. `--header` can add a header but can't remove one, so `--header 'X-A:'` is an error too.
- **A `-P` upstream keeps its own headers.** A custom header with the same name as one the upstream sent is not added.
- **`Strict-Transport-Security`** only means something over HTTPS, so use it with `--tls` or behind a proxy that terminates TLS.
- **`SERV_HEADER`** takes one `Name: value` per line, because a value often holds commas. For more than a couple of headers, the config file is easier: `header = ["X-Frame-Options: DENY", "Referrer-Policy: no-referrer"]`.
- **Known limit.** A request that hyper rejects before it reaches serv (a request line it can't parse, headers that are too large) gets a plain error response without the custom headers.

## Health check

`GET /__serv/health` answers 200 `ok`. It is always on and has no flag. It needs no login, even with `--auth`, and it reveals nothing else. Only that exact path is open.

- **Prefix and TLS.** With `--path-prefix /files` it is `/files/__serv/health`. With `--tls`, probe `https://` and tell the probe to accept a self-signed certificate.
- **Random route.** With `--random-route` the check is under the random route too, so a fixed probe URL can't reach it, and `/__serv/health` is a 404. Don't combine the flag with a health probe.
- **Logging.** Probes show up in the request log like any other request. `-s` turns the log off on the terminal, and `--log-format off` turns it off everywhere.
- **The official Docker image has this check built in.** It probes `/__serv/health` on `SERV_PORT`. A setup with `--path-prefix`, `--tls` or a port from a flag needs an override; see [Health check](docker.md#health-check) in the Docker guide.
- **In an image of your own,** an image based on the official one (`FROM ghcr.io/codemonkey800/serv`) keeps the check. Any other image needs its own. Pin the port, because without `-p` serv moves to the next free port, and probe with `wget`, which busybox-based images have and minimal images often lack `curl`:

```dockerfile
CMD ["serv", "-p", "8080", "/data"]
HEALTHCHECK --interval=30s --timeout=3s CMD wget -q -T 2 -O /dev/null http://127.0.0.1:8080/__serv/health || exit 1
```

serv stops cleanly on SIGTERM, so the image needs no `STOPSIGNAL`.

## Shell completions and man page

The Homebrew formula, the `.deb`, the `.rpm` and both AUR packages install completions for bash, zsh and fish, and the `serv(1)` man page. Nothing to do after those installs.

For any other install, serv prints them. Both flags print on stdout and exit without starting the server, and they ignore the `SERV_*` variables.

```sh
# bash
mkdir -p ~/.local/share/bash-completion/completions
serv --completions bash > ~/.local/share/bash-completion/completions/serv

# zsh: any folder on your fpath, then run compinit
mkdir -p ~/.zfunc
serv --completions zsh > ~/.zfunc/_serv

# fish
mkdir -p ~/.config/fish/completions
serv --completions fish > ~/.config/fish/completions/serv.fish

# PowerShell: add this to your $PROFILE
serv --completions powershell | Out-String | Invoke-Expression

# man page
mkdir -p ~/.local/share/man/man1
serv --manpage > ~/.local/share/man/man1/serv.1
```

For zsh, add `fpath+=~/.zfunc` before `compinit` in `~/.zshrc`. `--completions elvish` is also available. To read the man page without installing it, run `serv --manpage | man -l -`.
