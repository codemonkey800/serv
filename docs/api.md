# serv HTTP API

This is the contract between the server and the web UI. Every route, query parameter and JSON
field is listed here. All internal routes live under `/__serv/`; every other path serves files, except `/dav/` with `--webdav`, which is [WebDAV](#webdav). Every route here is shown at the root. With `--path-prefix /files`, each one moves under it: `/files/__serv/api/info`, `/files/dav/`.

## Conventions

- **Paths** are root-relative and start with `/`. Folders end with `/`. The root is `/`.
  Paths sent to serv, in query strings and JSON bodies, are URL-encoded. Paths in JSON
  responses (Entry, Listing, search results) are plain, not encoded; encode them before
  putting them in a URL. The exception is `subtitles`, whose `path` and `src` are already
  URL-encoded so `src` can be used as is.
- **Path prefix**: with `--path-prefix /files`, serv handles only paths under `/files/` and
  strips the prefix before routing, so every other rule here applies to the rest of the path.
  Paths in JSON, `path=` values and request bodies stay root-relative, with no prefix.
  URLs that serv writes carry it, because clients use them as they are: `Location` and
  `Content-Location` headers, WebDAV `href`s, `subtitles[].src`, `info.lanUrls` (each ends in
  `{prefix}/`), the live reload `<script>` tag, and the shell's asset URLs. A request for the bare `/files` gets a 301 to `/files/`,
  with the query kept. Anything else outside the prefix gets a 404, with no `WWW-Authenticate`
  and without `--spa`, `-P` or `404.html` being tried. The body is a JSON `not_found` error
  when the client prefers JSON, else a built-in page with no link home. Neither names the
  prefix. The proxy must pass the prefix through, not strip it. `--random-route` adds one random
  segment under the prefix (or at the root when there is none), new on every start; everything
  in this bullet applies to the whole of it, so `info.lanUrls` and `X-Forwarded-Prefix` carry
  the segment.
- **Booleans** in query strings are `1` for true; absent means false (`hidden=1`).
- **Times** are epoch milliseconds.
- **JSON** responses use `Content-Type: application/json` and `X-Content-Type-Options:
  nosniff`. Inside strings, `<`, `>` and `&` are written as `\u003c`, `\u003e` and
  `\u0026`, so a file name can never be read as HTML. Any JSON parser reads them back.
  They also carry `Cache-Control: no-store`, errors included, so a listing is never stale
  after a write and a custom `--header 'Cache-Control: ...'` never reaches them.
- **Basic auth**: with any user defined (`--auth`, or `--username` and `--password`), every
  route except `/__serv/health` needs the credentials of one of them. Every user has the
  same access. Without credentials, or with wrong ones, a request gets 401 `unauthorized`
  with `WWW-Authenticate: Basic realm="serv"`. With no user defined, `Authorization` is
  ignored.
- **Custom headers**: with `--header`, every response on this page also carries those headers,
  unless it already has a header of that name. That includes the write routes and `/dav`,
  where serv itself sends no CORS headers, so a CORS header given with `--header` reaches
  them. It doesn't open them: the write checks (`X-Serv-Write`, `Origin`, `Host` and auth)
  apply whatever headers are added.
- **`-d false`** turns off listings. Then `list`, `search`, `size` and `download` return 404
  `not_found` before looking at their parameters. `--webdav` refuses to start with it.
- **Single file**: when `PATH` is a file, the root is that one file. It answers at `/` and at
  `/<name>`, the last part of the path as given (a symlink keeps the link's name; the match is
  exact, so `/<name>/` and a different case are 404). Every other path is `not_found`, before
  the filesystem is touched, whatever the route. `list`, `search`, `size` and `download` return
  404 `not_found` as with `-d false`. `thumb`, `meta`, `zip/list`, `zip/entry`, `vtt` and `?hash`
  answer only for the file (`path=/<name>` or `path=/`) and 404 for anything else. `subtitles`
  always returns `{"tracks": []}`, because sidecar files are other files. The `fs/*` routes,
  `fs/move` included, return 403 `write_disabled`, and `/dav/` is an ordinary missing path.
  serv refuses to start with any write flag, `--webdav` or `--spa`, and when `--no-dotfiles` or
  `--hide` would hide the file's name. Over a `unix:` socket it works the same, and `info` has
  empty `lanUrls`.

## Shapes

### Entry

```json
{
  "name": "photo.jpg",
  "path": "/pics/photo.jpg",
  "kind": "image",
  "mime": "image/jpeg",
  "size": 48213,
  "mtime": 1764547200000,
  "isDir": false,
  "isSymlink": false,
  "hidden": false
}
```

- `kind` is one of `directory`, `image`, `video`, `audio`, `pdf`, `markdown`, `code`, `text`,
  `csv`, `json`, `font`, `archive`, `html`, `other`.
- `size` is 0 for folders. `hidden` is true for dotfiles.
- `linkTarget` is present only on a symlink that resolves inside the root. It is the root-relative path of the final target, with a trailing `/` for a folder (`/` for the root itself), and not URL-encoded. It is omitted, never `null`, on every other entry, on a link leaving the root (listed only with `--follow-external-symlinks`), when the target is not valid UTF-8, when a part of the target path is a dotfile and `--no-dotfiles` is set, when a part matches `--hide`, on a broken link in a write response, and in every write response when directory listings are off (`-d false`). A write response for a link leaving the root also describes the link itself, not the outside target. Paths outside the root are never shown. Example: `{ "name": "latest", "path": "/pics/latest", "isSymlink": true, "linkTarget": "/pics/2025/", ... }`.

### Listing

```json
{ "path": "/pics/", "parent": "/", "can": ["read"], "writable": false, "entries": [Entry, ...] }
```

`parent` is `null` at the root. `can` lists the operations the caller has in this folder, in the
order `read`, `upload`, `mkdir`, `rename`, `delete`. It is per folder: with `--allow-upload=inbox`,
`/inbox/` and the folders under it list `upload` and every other folder does not. It is what both
[write path checks](#folder-limits) allow, so it is what a write to that folder can do: a symlink
that leads to a folder with fewer operations lists only what both ends allow. `writable` is true
when `can` holds any write operation. A folder outside the served folder, reached through a link with
`--follow-external-symlinks`, lists only `read`: writes never go there.

### Error

```json
{ "error": "not_found", "message": "not found" }
```

| code              | status | meaning                                         |
| ----------------- | ------ | ----------------------------------------------- |
| `bad_request`     | 400    | malformed path or parameter (405 for a method, 416 for an unsatisfiable `Range`) |
| `unauthorized`    | 401    | basic auth missing or wrong                     |
| `forbidden`       | 403    | the path is outside what serv may serve, the operation isn't allowed (`--allow-*`), the operation isn't allowed in that folder, or the folder is pinned |
| `not_found`       | 404    | nothing there                                   |
| `conflict`        | 409    | the target exists, or a folder isn't empty      |
| `too_large`       | 413    | the upload exceeds `--max-upload`, or a subtitle file is over 32 MiB |
| `unsupported`     | 415    | an archive that is unreadable, encrypted, uses an unsupported compression method, or has more than 200,000 entries |
| `write_disabled`  | 403    | a write route with no write operation on, or a failed write guard |
| `internal`        | 500    | unexpected server error                         |
| `bad_gateway`     | 502    | proxy upstream unreachable                      |
| `not_implemented` | 501    | the route isn't built yet; no v1 route returns it |

## Routes

```
GET|HEAD /__serv/health      text/plain "ok"; no login needed
GET  /__serv/api/info        {version, rootName, title?, file: Entry|null, writable, can, auth, tls, liveReload, thumbs, readme, ffmpeg, lanUrls[], maxUpload|null}
GET  /__serv/api/list?path=&hidden=1   Listing  (also: GET /<dir>/ with Accept: application/json)
GET  /__serv/api/search?q=&path=&limit=&hidden=1   {results:[{path,name,kind,isDir,score,indices[]}], truncated, indexing}
GET  /__serv/api/size?path=          {bytes, files, partial}
GET  /__serv/api/meta?path=          {width?, height?, exif: {label: value}|null, orientation?, video?: {codec, width, height, durationMs}}
GET  /__serv/api/subtitles?path=     {tracks:[{path, src, lang|null, label, format: "vtt"|"srt"}]}
GET  /__serv/api/zip/list?path=&prefix=   {prefix, entries:[{name, entry, isDir, size, compressedSize, mtime|null, kind}]}
GET  /__serv/zip/entry?path=&entry=  raw decompressed entry bytes
GET  /__serv/thumb?path=&size=128|256|512   image/jpeg or image/png; 404 = no thumbnail
GET  /__serv/vtt?path=               text/vtt (converts .srt)
GET  /__serv/download?path=&format=zip|tar|tar.gz   a folder as a streamed zip, tar or tar.gz
PUT  /__serv/api/fs/upload?path=<dir>&name=<rel name>&onConflict=fail|overwrite|rename   raw body -> Entry
POST /__serv/api/fs/mkdir   {path, name}         -> Entry
POST /__serv/api/fs/rename  {path, newName}      -> Entry
POST /__serv/api/fs/move    {path, dest}         -> Entry
POST /__serv/api/fs/delete  {path, recursive}    -> {ok: true}
GET  /__serv/livereload      text/event-stream (event: reload | css, data: root-relative path, no leading /)
GET  /__serv/livereload.js
GET  /__serv/assets/*file    embedded UI assets
OPTIONS|PROPFIND|GET|HEAD /dav, /dav/, /dav/<path>   read-only WebDAV, with --webdav (see below)
GET|HEAD /<anything else>    raw files; ?view / ?browse -> UI; ?raw / ?simple -> plain folder listing; ?download -> attachment; ?hash -> SHA-256 hex
```

Any other path under `/__serv/` returns 404 `not_found`. A known route called with the wrong
method returns 405 with code `bad_request`.

### Notes per route

- **health**: 200 with the body `ok` and `Cache-Control: no-store`. `HEAD` works too. It never asks for credentials and ignores an `Authorization` header, so it also answers when the header is wrong. Only the exact path is exempt: `/__serv/health/` and every other route are checked as usual. Under a path prefix it is `/files/__serv/health`. With `--random-route` it is under the random route as well, and `/__serv/health` is a 404. Another method gets 405, except `OPTIONS` with `--cors`, which the CORS layer answers first. It says the process answers HTTP, not that the served folder is readable.
- **info**: `rootName` is the root folder's name, or its full path when it has none. `auth` is true when at least one user is defined.
  `file` is `null` when serving a folder. When serving a single file it is that file's Entry, with `path` set to `/<name>`, and `rootName` is the served name (the link's name for a symlink).
  `thumbs` is false with `--no-thumbs`. `readme` is false with `--no-readme`. `ffmpeg` is true when ffmpeg was found on PATH.
  `title` is the `--title` text, trimmed and not escaped. It is left out when the flag isn't set. It is a label only: `rootName`, download names and the WebDAV display name don't change.
  `writable` is true when the caller holds a write operation in any folder, even when `can` has none, so the UI loads its write layer when only a subfolder is writable. `can` lists the caller's operations at the root, in the same
  order as a Listing's `can`; each Listing's `can` gives them per folder.
  `lanUrls` is the list the banner prints: IPv4 URLs first, then IPv6 ones when serv listens on IPv6. A Unix socket adds no URL, so the list is empty when serv listens only on sockets. `maxUpload` is in bytes, or `null` when unlimited.
  There is no README route. The UI picks the README from the `Listing` entries (so hidden-file and symlink rules apply) and fetches it as a raw file.
- **list**: `path` defaults to `/` and must be a folder; a file gives 400 `bad_request`.
  Dotfiles are listed only with `hidden=1`, and never with `--no-dotfiles`. Names matching
  `--hide` are never listed, with or without `hidden=1`. Folders sort
  first, then natural case-insensitive name order. Names that aren't UTF-8, broken symlinks,
  and symlinks leaving the root (without `--follow-external-symlinks`) are left out. A folder
  serv can't read gives 403 `forbidden`.
- **search**: `q` is required (400 when empty). `limit` defaults to 100 and is clamped to
  1..1000; a non-number gives 400. `path` scopes results to a folder; a file gives 400.
  `hidden=1` includes dotfiles, and is ignored with `--no-dotfiles`. Names matching `--hide`, and anything under a folder that matches, are never indexed or counted in folder sizes. `indices` are sorted
  char positions within `path` that matched. `indexing` is true, with empty `results`, when
  the first index build takes longer than 300 ms. `truncated` is true when the index hit its
  cap of 1,000,000 entries, not when `limit` cut the results.
- **size**: totals for a folder, recursive, without following symlinks. `path` defaults to
  `/`; a file gives 400. `partial` is true when the walk hit its deadline. Results are cached
  for 30 seconds.
- **meta**: `path` is required. Fields present depend on the kind. Images get `width` and
  `height` when readable, `exif` (an object of display labels, or `null` without EXIF) and
  `orientation` when EXIF has one. Videos get `video` only when ffprobe is on PATH and reads
  the file; its fields can each be `null`. Other kinds return `{}`.
- **subtitles**: same-folder sidecars of a video; `path` must be a file. Tracks without a
  language sort first. `path` and `src` are URL-encoded. `src` is a `/__serv/vtt?path=` URL
  for srt, or the raw file URL for vtt. Under a path prefix `src` starts with it
  (`/files/__serv/vtt?path=/v/a.srt`), while `path` and the `path=` value stay root-relative.
- **vtt**: `path` must end in `.srt` or `.vtt` (400 otherwise). Files over 32 MiB give 413
  `too_large`.
- **zip/list**: one level under `prefix` (default the archive root). A `prefix` that isn't a
  folder in the archive gives 404. `entry` is the exact name to pass to `zip/entry`. `mtime`
  is `null` when the archive has no time for the entry.
- **zip/entry**: `entry` is required. Sends `Content-Length` and `Accept-Ranges: none`.
- **thumb**: any other `size` gives 400. With `--no-thumbs`, every request gets 404.
  Responses carry an `ETag` and `Cache-Control: private, max-age=86400`; a matching
  `If-None-Match` gets 304.
- **download**:
  - `path` must be a folder.
  - `format` defaults to `zip`. It is `zip`, `tar` or `tar.gz`, in lowercase. Any other value,
    including an empty one, gives 400 `bad_request`.
  - Each format has its own `Content-Type` and file name. `<dir>` is the folder's name, or the
    root folder's name for `/`.

    | `format` | `Content-Type` | File name | Layout |
    | --- | --- | --- | --- |
    | `zip` (default) | `application/zip` | `<dir>.zip` | flat: `a.txt`, `sub/b.bin` |
    | `tar` | `application/x-tar` | `<dir>.tar` | under one folder: `<dir>/a.txt` |
    | `tar.gz` | `application/gzip` | `<dir>.tar.gz` | the same tar, gzipped |

  - The response is `Content-Disposition: attachment`, with `filename*` added for non-ASCII
    names. There is no `Content-Length`. `Cache-Control` is `no-store`. The body is never
    compressed in transit, so there is no `Content-Encoding`.
  - A tar keeps the read, write and execute bits and modification times, and drops setuid,
    setgid and sticky. Owner ids are 0 and owner names are
    empty. Symlinks are followed and stored as regular files and folders, never as links.
    The tar skips the same things as the zip: dotfiles (with `--no-dotfiles`), names matching `--hide` at any depth, and links
    leaving the root (without `--follow-external-symlinks`).
  - A file that changes size while it is read is cut, or padded with zeros, to the size in its
    header. A read error mid-file ends the stream early, so the client sees a failed download.
- **livereload**: both routes return 404 `not_found` without `--live-reload`. Changes are
  debounced for 100 ms into one event. The event is `css` when every changed file is a
  `.css`, else `reload`. Upload temp files are ignored, and so is a path with a name that `--hide` matches or that `--no-dotfiles` excludes, so its name is never sent. With `--live-reload`, served HTML
  gets `<script src="/__serv/livereload.js">` before `</body>`; under a path prefix the
  `src` starts with it (`/files/__serv/livereload.js`). The script finds the event stream
  next to itself, so it works under any prefix.

### Raw files

- `?view` on a file, with an `Accept` header that includes `text/html`, returns the UI viewer.
- A folder path without a trailing `/` gets a 301 to the slash form. Under a path prefix the
  `Location` keeps the prefix (`/files/dir/`).
- A folder without `index.html` returns the UI browser; `?browse` forces it even when
  `index.html` exists. A folder request whose `Accept` prefers `application/json` over
  `text/html` returns a Listing; `hidden=1` works there too.
- `?raw` and `?simple` on a folder return a listing rendered on the server, for clients without JavaScript.
  - **Trigger.** Only the bare key counts, as with `?hash`. `?raw=1` and `?simple=1` are ordinary query strings. On a file both are ignored and the file is served as usual. They win over `index.html`, `?browse` and `Accept: application/json`. With both, `?simple` wins. `?hash` on a folder is still a 400.
  - **`?raw`.** `text/html; charset=utf-8`. A table with one row per entry: name, size in bytes and modification time in UTC. A symlink row ends its name cell with ` -> /root/relative/target` after the name link, or ` (link)` when it has no `linkTarget`. That text is plain, not a link, so `wget -r` has nothing extra to walk. Folder links keep `?raw`, file links are the raw file, and a `../` row links to the parent except at the root. Hrefs are absolute paths, percent-encoded, and start with the path prefix. Names are HTML-escaped, with control characters shown as U+FFFD. With `--title`, `<title>` and the heading read `<title text> - Index of <path>`, escaped the same way. There is no script or style. It is sent with `Content-Security-Policy: default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'`.
  - **`?simple`.** `text/plain; charset=utf-8`. One name per line, each line ending in a line feed, folders with a trailing `/`. Names are as on disk, not URL-encoded. A name with a control character, such as a line break, is left out. An empty folder gives an empty body.
  - **Rules.** The same entries and order as `list`. `hidden=1` adds dotfiles, and the links in `?raw` keep it. `--no-dotfiles`, `--hide`, symlinks and basic auth apply as for `list`. With `-d false` the request takes the fallback chain, so 404 by default. A folder serv can't read gives 403 `forbidden`, as a JSON error. Both send `Cache-Control: no-cache` and `X-Content-Type-Options: nosniff`.
  - **Shell.** The UI shell carries a `<noscript>` link to `?raw`. It is a relative link, so it works under any path prefix. With `--title` the shell's `<title>` is that text, HTML-escaped. Otherwise it is `serv`.
- `?download` adds `Content-Disposition: attachment`.
- **Single file.** The root file is the response at `/` and at `/<name>`, with the same bytes, `ETag` and `Content-Type`. At `/` the URL carries no name, so the response adds `Content-Disposition: inline; filename="<name>"` (`attachment` with `?download`), which makes `curl -OJ` and Save As use the right name. `/<name>` has none. `?view` with an `Accept` that includes `text/html` returns the UI viewer at `/<name>` only. At `/` it is a 302 to `{prefix}/<name>?view`, with the query kept. The `-g` and `-b` siblings, `404.html` and every other file in the folder are never opened, even with `--follow-external-symlinks`. A path that isn't the file takes the fallback chain, so `-P` still proxies, but `--spa` can't be on.
- `?hash` on a file returns its SHA-256 instead of its bytes.
  - **Trigger.** Only the bare key counts, alone or next to other parameters (`?download&hash`). `?hash=` and `?hash=abc` are ordinary query strings, so the file is served as usual. That keeps cache-busters like `app.js?hash=3f2a1` working.
  - **Response.** 200 with exactly 64 lowercase hex characters and no trailing newline, so it compares directly with `sha256sum`. Headers: `Content-Type: text/plain; charset=utf-8`, `Content-Length: 64`, `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`. There is no JSON form.
  - **Access.** It goes through the same checks as a plain `GET` of the file (auth, `--no-dotfiles`, `--hide`, symlinks, `..`), with no flag of its own. A missing path takes the usual fallback chain.
  - **Folders.** A folder, with or without the trailing `/`, and anything that is not a regular file gives 400 `bad_request`. There is no redirect, and `index.html` is not hashed in its place.
  - **Which bytes.** The digest is of the file on disk. Precompressed siblings (`-g`, `-b`), on-the-fly compression and the `--live-reload` script change nothing, so HTML that `--live-reload` serves with a script added will not match its digest. `Range` is ignored. `-e` applies as usual: `/page?hash` hashes `page.html`.
  - **`?view` and `?download`.** `?view` with an `Accept` that includes `text/html` still returns the UI. `?hash` wins over `?download`, so there is no `Content-Disposition`.
  - **`HEAD`** returns the same headers and an empty body without reading the file.
  - **Cost.** The file is read in 1 MiB chunks on a blocking thread, and at most two files are hashed at once. Further requests wait their turn. Digests are cached in memory by path, size and modification time (up to 4096 entries), so a changed file is hashed again and a repeat request answers at once. The cache is dropped on restart.
  - **Large files.** The response is sent only after the whole file has been read, so a big file can take a while. If the client disconnects, hashing stops. Behind a reverse proxy, raise its read timeout; a proxy that gives up first never gets the digest.
- Methods other than GET and HEAD get 405 `bad_request` with `Allow: GET, HEAD`. With `-P`,
  they go to the proxy when the path doesn't exist.
- A path that resolves to nothing tries, in order: the `--spa` file (GET or HEAD that
  accepts HTML, last segment without an extension), the `-P` proxy (502 `bad_gateway` when
  unreachable), a root `404.html`, then a built-in 404: JSON when the client prefers it,
  else a small HTML page.

```sh
curl 'http://127.0.0.1:8080/big.iso?hash'
sha256sum big.iso
curl 'http://127.0.0.1:8080/photos/?simple'
```

### Write routes

The `/__serv/api/fs/*` routes check these guards in order. Each failure is 403
`write_disabled`, except step 2:

1. A write operation must be on somewhere: `--write`, or an `--allow-*` flag with or without a folder.
2. The caller must hold the route's own operation (`upload`, `mkdir`, `rename` or `delete`; `move`
   needs `rename`) in some folder, else 403 `forbidden`. The check runs before the body is read.
   Which folder is checked next, under [Folder limits](#folder-limits).
3. The header `X-Serv-Write: 1` must be present.
4. An `Origin` header, when sent, must match the request's host: scheme defaults aside,
   the same host and port as `Host` (or the URI authority on HTTP/2). No `Origin` passes.
5. Without a login, the host must be an IPv4 or bracketed IPv6 literal, `localhost`,
   or a `*.localhost` name, compared case-insensitively with the port and a trailing dot
   dropped. It comes from `Host`, else the URI authority; none at all fails. This blocks DNS
   rebinding, where an attacker's hostname resolves to serv and so looks same-origin.

They never get CORS headers, even with `--cors`.

At startup, `--write` or any `--allow-*` flag, with or without a folder, on a non-loopback address
(a Unix socket counts as local) refuses to run without a login (`--auth`, or `--username` and
`--password`), unless `--unsafe-open-write` is given.

- **upload**: `path` defaults to `/` and must be a folder. `name` is required and may hold
  `/`, which creates the missing folders. The body streams to a temp file that is moved into
  place when complete. A `Content-Length` over `--max-upload` gives 413 before the body is
  read. New folders in `name` need `mkdir` too: without it the answer is 403 `forbidden` and
  nothing is created.
  - **`onConflict`** says what happens when the name is taken. `fail` is the default: an
    existing file gives 409. `overwrite` replaces an existing file. `rename` keeps both and saves
    the new file under a numbered name.
  - **Numbering.** Only the last segment of `name` is numbered, never the folders in it. The
    segment splits at its last `.` unless that dot is its first character, and ` (n)` goes
    before the extension, using the first free `n` from 1 up (gaps are filled):
    `photo.jpg` -> `photo (1).jpg`, `a.tar.gz` -> `a.tar (1).gz`, `.env` -> `.env (1)`,
    `Makefile` -> `Makefile (1)`, `trip/IMG.HEIC` -> `trip/IMG (1).HEIC`. A free name is saved
    unchanged.
  - **The `Entry`** has the final `name` and `path`. Compare `name` with the one you sent to see
    whether it was numbered.
  - **`rename` needs only `upload`** (plus `mkdir` for new folders, as always). It never replaces
    or removes anything, and it steps around whatever holds the name: a file, a folder or a
    symlink. With `fail` or `overwrite`, a folder with the name always gives 409. A symlink at the
    name that leaves the root, or points nowhere, still gives 403 in every mode.
  - **Concurrent uploads** of one name are safe. The name is chosen atomically when the temp file
    moves into place, so each upload gets its own file and none replaces another.
  - **`overwrite=1`** is the older spelling of `onConflict=overwrite`. When both are sent,
    `onConflict` wins and `overwrite` is ignored. Without `delete`, `overwrite` in either
    spelling is treated as `fail`, so an existing file gives 409.
  - **Errors.** An `onConflict` other than `fail`, `overwrite` or `rename` (including an empty or
    differently cased value) gives 400 `bad_request` (`onConflict must be fail, overwrite or
    rename`) before the body is read, and nothing is created. A numbered name over 255 bytes gives
    400 `bad_request` (`the numbered name is too long`); when the name is taken and even ` (1)`
    doesn't fit, this arrives before the body is read, while a longer number can still give it
    after the body is read. If `name` and its first 9999 numbered names are all taken,
    the answer is 409 `conflict` (`too many copies of that name`).
  - **File mode.** With `--upload-mode`, the file gets that mode before it moves into place, so it
    never appears under its final name with another mode. It applies to every `onConflict` value:
    a numbered copy gets it, and so does a file that replaces another. Folders created from
    `name`, and by `mkdir`, follow the umask. Without the flag the umask decides. If the mode
    can't be set, the answer is 500 `internal` and the file is not created; folders created from
    `name` stay.
- **mkdir**: `name` is a single segment. An existing name gives 409.
- **rename**: within the same folder, never replacing anything: an existing `newName` gives
  409. A case-only rename works on case-insensitive filesystems.
- **move**: `path` goes into the folder `dest`, which is a folder, not the new full path. The
  entry keeps its name, and `dest` works with or without a trailing `/`. Both are percent-encoded
  root-relative paths, and `/` is the root. The `Entry` is the moved one: its `path` is the decoded
  path in `dest`, as requested (`/dest/doc one.txt`), so a `dest` that is a symlink to a folder in
  the root is reported as asked, though the entry lands in the real folder. A move never replaces
  anything: the name is checked just before the move, like `rename`, so a request that takes the
  same name in that instant can still win the race:
  - A name already taken in `dest` (a file, folder, symlink or broken link) gives 409
    `conflict`, and so does a `dest` that is the folder the entry is already in.
  - A folder moved into itself or its own subtree gives 400 `bad_request`, and so does a `dest`
    whose requested path is the entry or goes through it (`{"path": "/link", "dest": "/link/"}`
    with a link to a folder), because that path stops existing once the entry has moved. A
    missing `path` or `dest` gives 404, and a `dest` that is a file gives 400, with or without a
    trailing `/`.
  - A move to another filesystem, such as a mount point inside the root, gives 400
    `bad_request` (`can't move between filesystems`). There is no copy-and-delete fallback.
  - A symlink moves as the link itself, and its target is untouched. A `dest` that leads out of
    the root through a link is 403, even with `--follow-external-symlinks`.
  - A relative link keeps its text when it moves, so it can end up pointing somewhere else. When
    the moved entry is itself a symlink with a relative target, the target is resolved lexically
    from `dest`, and a move that would aim it out of the root gives 403 (`../..` moved from
    `/a/b` to `/`). Links inside a moved folder aren't checked, and neither are links met along
    the target's path, so a link that now reaches outside is still only followed with
    `--follow-external-symlinks`.
  - It respects `--no-dotfiles` and `--hide`: a hidden source, or a `dest` that is hidden or
    under a hidden folder, gives 404, as for the other writes.
  - `move` needs `rename`, in the folder the entry leaves and in `dest`, each as asked and at its
    real location (see [Folder limits](#folder-limits)). `can` has no `move`: it follows `rename`.
- **delete**: permanent; there is no trash. `recursive` defaults to false, and a non-empty
  folder without it gives 409. A symlink loses only the link. A recursive delete of a visible folder also removes the hidden names inside it, while a plain delete of a folder that holds only hidden names gives 409 (`the folder isn't empty; pass recursive`).
- The root can't be renamed, moved or deleted (400). With `--no-dotfiles`, new dotfile names give
  403 `forbidden`, and with `--hide`, so do new names that match a pattern (`the name matches a --hide pattern`). Renaming, moving or deleting an existing hidden entry, or writing under a hidden folder, gives 404. JSON bodies are limited to 64 KiB; a bigger or malformed one gives 400.

#### Folder limits

`--allow-upload=inbox` and the three other switches with a folder give each folder its own set of
operations. The closest rule wins: a write in `/inbox/a/` follows the rule for `/inbox`, and one in
`/other/` follows the rule for `/`. After guards 1 to 5 each route checks the folder it acts in
twice, and both must allow the operation:

- **As asked**: the folder named by the request, before the disk is touched.
- **Real location**: the folder the request resolves to, after symlinks. This stops a link inside
  an allowed folder from reaching a folder that isn't allowed, and a link outside it from reaching
  in. A folder that doesn't exist yet is checked at its deepest existing ancestor.

What each route needs:

| Route | Operation, in which folder | Also |
| ----- | -------------------------- | ---- |
| `upload` | `upload` in the target folder: `path` plus the folders in `name` | `mkdir` in the parent of each new folder. `onConflict=overwrite` acts as `fail` unless `delete` holds in the target folder. `rename` needs nothing more. All of it is checked before the body is read |
| `mkdir` | `mkdir` in the folder `path` | |
| `rename` | `rename` in the folder that holds the entry | The pinned check below |
| `move` | `rename` in the folder that holds the entry and in the folder `dest` | The pinned check below. Both folders are checked as asked and at their real location, so a limit can't be dodged by moving in or out |
| `delete` | `delete` in the folder that holds the entry | The pinned check below |

A refusal is 403 `forbidden` with the message `{op} is not allowed in {folder}`, for example
`upload is not allowed in /`. The folder is the one named in the request, root-relative and ending
in `/`, never its real location, so a symlink's target is not revealed. The refusal comes before
the body is read, and nothing is created or changed.

A symlink is the entry itself for `rename`, `move` and `delete`: they act on the link and are judged by the
folder that holds it, never by its target. The target is unchanged.

**Pinned folders.** A folder with a rule of its own, or one that holds such a rule below it, can't be
renamed, moved or deleted, by any caller: with `--allow-upload=a/b`, neither `/a` nor `/a/b` can be
renamed, moved or deleted, not even with `recursive`. Doing so would change which folder the rule covers. The answer
is 403 `forbidden`: `this folder has its own access rule, or holds one, so it can't be renamed or
deleted`. Files and other folders inside are not pinned. A symlink to a pinned folder is not pinned.
The folder is recognized by what is on disk, not by the name in the request: on a case-insensitive
filesystem `/INBOX` is the pinned folder `inbox` too.

## WebDAV

With `--webdav`, `/dav`, `/dav/` and `/dav/<path>` are a read-only WebDAV (class 1) mount of the root folder: `/dav/a.txt` is `<root>/a.txt`. Without the flag none of this exists, and `/dav/...` is an ordinary file path. It follows the same rules as the rest of serv for path safety, auth, `--no-dotfiles`, `--hide` and symlinks. Errors are the JSON [Error](#error) bodies.

### Methods

| method | response |
| ------ | -------- |
| `OPTIONS` | 200 for any path under `/dav`, without touching the filesystem. `DAV: 1`, `Allow: OPTIONS, GET, HEAD, PROPFIND`, `MS-Author-Via: DAV` and `Content-Length: 0` |
| `PROPFIND` | 207 `Multi-Status` with an XML body; see below |
| `GET`, `HEAD` on a file | The raw file: `Range`, `ETag`, `Last-Modified` and conditional requests work as for [raw files](#raw-files) |
| `GET`, `HEAD` on a folder | 302 to the same folder in the web UI, such as `/dav/a/` to `/a/` |
| anything else | 405 `bad_request` with `Allow: OPTIONS, GET, HEAD, PROPFIND`. The request body is never read, and `--write` changes nothing |

A path that doesn't exist is a 404 JSON error. It never falls through to `--spa`, `-P`, `404.html` or the built-in 404 page.

### PROPFIND

**Depth.** `0` is the resource itself; `1` adds a folder's children. A missing header means `1`, not `infinity` as the RFC says. `infinity` (any case) is 403 with the body `<D:error xmlns:D="DAV:"><D:propfind-finite-depth/></D:error>`. Any other value is 400 `bad_request`. A file answers the same at either depth.

**Body.** At most 64 KiB; a bigger one is 413 `too_large`, from `Content-Length` before any read or while reading. An empty body means `allprop`. Otherwise it is a `propfind` element in the `DAV:` namespace holding one of:

- `allprop`, optionally followed by `include`, which can name more properties.
- `propname`, which lists the property names without values.
- `prop`, which lists the properties wanted, in request order.

Malformed XML, any other structure, and any `DOCTYPE` (which also rules out entities) are 400 `bad_request`.

**Properties.** All are in the `DAV:` namespace. `allprop` and `propname` list them in this order:

| property | file | folder |
| -------- | ---- | ------ |
| `displayname` | the name as requested; the root's name for `/dav/` | same |
| `resourcetype` | empty | `<D:collection/>` |
| `getcontentlength` | size in bytes | not reported |
| `getcontenttype` | the MIME type, honoring `--mimetypes` | not reported |
| `getetag` | the same `ETag` GET sends | not reported |
| `getlastmodified` | modification time, HTTP date | same |
| `creationdate` | birth time, RFC 3339 UTC; where the filesystem has none, the earlier of ctime (Unix only) and mtime | same |
| `supportedlock` | empty, so no locks | same |
| `lockdiscovery` | empty | same |

Any property the response can't give, such as an unknown name, another namespace, or `getcontentlength` on a folder, comes back in a second `propstat` with `HTTP/1.1 404 Not Found`. That includes names listed under `include`. `propname` lists only the properties that apply. A property of a different namespace is echoed as `<name xmlns="ns"/>`.

**Response.** `207` with `Content-Type: application/xml; charset=utf-8`, `Cache-Control: no-cache` and `X-Content-Type-Options: nosniff`. A folder at Depth 1 is streamed, with no `Content-Length`, so memory doesn't grow with the folder size. A folder asked for without its trailing slash is answered, not redirected, with `Content-Location` set to the slash form. Conditional headers are ignored.

### Hrefs and names

- Every `href` is absolute-path, starting with `/dav` (`/files/dav` under a path prefix, and so are `Content-Location` and the redirect to the UI), and percent-encoded per UTF-8 byte: everything except letters, digits, `-`, `_`, `.` and `~` is escaped. Folders end with `/`.
- XML text is escaped, and characters XML can't hold are replaced with U+FFFD.
- Names that aren't UTF-8 are left out of listings.

### Hidden files and symlinks

- Dotfiles are served and listed by default, and hidden and refused (404) with `--no-dotfiles`. With `--hide`, names matching a pattern are hidden and refused (404) the same way. A symlink with a visible name that points into a hidden folder is still listed and served, and only its `linkTarget` is withheld.
- Symlinks follow the file server's rules: one that leaves the root is 403 on GET and left out of listings unless `--follow-external-symlinks` is on, and a broken one is 404 and left out.
- Names that macOS probes for are always 404 on GET, HEAD and PROPFIND, and never listed: `.DS_Store`, `._*`, `.localized`, `.Spotlight-V100`, `.Trashes`, `.fseventsd`, `.TemporaryItems` and `.metadata_never_index*`. A folder with one of these names is unreachable too. Finder asks for them constantly, so the request log shows many harmless 404s. OPTIONS and the 405 methods skip this filter.

### Status codes

| status | when |
| ------ | ---- |
| 200 | `OPTIONS`; `GET` or `HEAD` on a file |
| 206, 304, 416 | `GET` with `Range`, a matching `If-None-Match`, or an unsatisfiable `Range` |
| 207 | `PROPFIND` |
| 302 | `GET` or `HEAD` on a folder |
| 400 | a bad path, `Depth` header or PROPFIND body |
| 401 | basic auth missing or wrong; it applies to `/dav` like everywhere else |
| 403 | `Depth: infinity`; a symlink out of the root; a folder serv can't read |
| 404 | nothing there, a probe name, a dotfile with `--no-dotfiles`, or a name matching `--hide` |
| 405 | any other method |
| 413 | a PROPFIND body over 64 KiB |

### What doesn't apply

Under `/dav`, these are ignored or off:

- `?view`, `?browse`, `?download` and `?hash`.
- `-e` (extensionless paths) and `-i` (`index.html` for folders), because a folder is never served as a page.
- `--spa` and `-P`.
- Live reload: no script is injected.
- Precompressed `.gz` and `.br` siblings (`-g`, `-b`). A file is sent as it is on disk. On-the-fly compression still applies when the client accepts it, including to PROPFIND bodies.
- CORS: `--cors` adds no headers under `/dav`, so its OPTIONS answer can carry the `DAV` header.

### Examples

```sh
curl -i -X OPTIONS http://127.0.0.1:8080/dav/
curl -X PROPFIND -H 'Depth: 1' http://127.0.0.1:8080/dav/
curl -H 'Range: bytes=0-99' http://127.0.0.1:8080/dav/notes.txt
```
