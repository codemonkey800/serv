# serv HTTP API

This is the contract between the server and the web UI. Every route, query parameter and JSON
field is listed here. All internal routes live under `/__serv/`; every other path serves files, except `/dav/` with `--webdav`, which is [WebDAV](#webdav). Every route here is shown at the root. With `--path-prefix /files`, each one moves under it: `/files/__serv/api/info`, `/files/dav/`.

## Conventions

- **Paths** are root-relative and start with `/`. Folders end with `/`. The root is `/`.
  Paths sent to serv, in query strings, JSON bodies and form bodies, are URL-encoded. Paths in JSON
  responses (Entry, Listing, search results) are plain, not encoded; encode them before
  putting them in a URL. The exception is `subtitles`, whose `path` and `src` are already
  URL-encoded so `src` can be used as is.
- **Several folders**: with [several or named PATHs](configuration.md#serve-several-folders),
  every path on this page is virtual, `/<name>/…`, in requests and responses alike. The name
  is matched exactly after one percent-decode, and a path under an unknown name is not found.
  `..` is a 400 as always, so a path never crosses into another folder. See
  [The top level](#the-top-level) for `/`.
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
- **Basic auth**: with any user defined (`--auth`, `--username` and `--password`, or
  `[[user]]`), every route except `/__serv/health` goes through the gate, which sorts a request
  by its `Authorization` header, and with `--auth-header` by the [proxy's header](#proxy-header)
  too. With no user defined, `Authorization` is ignored and every caller is anonymous.
  - **Valid credentials**: the request is that user's, signed in by password. Its `Authorization` header is removed before the
    request goes further, so it never reaches a `-P` upstream.
  - **Invalid credentials**, including a header that isn't basic auth: 401 `unauthorized` with
    `WWW-Authenticate: Basic realm="serv"`, on every route. A typo never falls back to anonymous.
  - **Locked-out peers** get 429 `too_many_attempts` with `Retry-After` in whole seconds.
    If verification is at capacity for other peers, a peer that isn't locked out and would need
    a new verification slot gets 503 `sign_in_busy`. See [Failed sign-in limits](auth.md#failed-sign-in-limits).
  - **No `Authorization`**, and no name from the proxy's header: 401 when no access rule grants `anyone` anything, as with
    `--username` alone. When some rule does (`--anonymous`, or an `[[access]]` rule for
    `anyone`), the request passes as anonymous and each route checks its own path, as in the
    **Permissions** convention below. `/__serv/health` is answered either way.
  - **The challenge** is left off a 401 for a request with `X-Serv-UI: 1` (the UI's own
    `fetch` calls) or with a `Sec-Fetch-Mode` other than `navigate` (images, video and
    `EventSource`, which can't carry a custom header). Browsers show a login dialog for any
    401 with a challenge, so this keeps a background request from opening one. A request with
    neither header, such as curl, rclone or a WebDAV client, gets the challenge. `GET /__serv?login`
    always carries it. No 401 carries it unless some user has a password, since nothing a
    login dialog sent could be accepted.
  - **Under `/dav`**, with `--webdav` and a user with a password defined, a request with no
    `Authorization` is always a 401 with the challenge, even when the gate is open and whether
    or not it carries the proxy's header: WebDAV clients send credentials only after one.
- **Permissions**: with `--anonymous` or `[[access]]` rules (see `docs/access-control.md`),
  each route needs an operation for the caller on the path. The model is in that document;
  these are the parts a client sees.
  - **`read`** is checked on the path as asked, before the disk is touched, and on its real
    location after symlinks. A file opened in place of the one asked for (`index.html`, the
    `-e` file, a `-g` or `-b` sibling, the `--spa` file, `404.html`) is checked the same way,
    and when it is refused it counts as missing. The `-P` proxy only gets a path the caller can
    read.
  - **A refusal is 401 or 403, never 404.** An anonymous caller gets 401 `unauthorized` when
    a user is defined, since signing in could help, with the challenge as described above.
    Anonymous with no user defined, and a signed-in caller, get 403 `forbidden`. A read
    refusal says `read is not allowed at <path as asked>`, and never names the real location.
    A write refusal says `<op> is not allowed in <folder>`, as under [Folder limits](#folder-limits).
  - **A missing path is refused too**, when the caller can't read where it would be: below a
    link into a closed folder, or in a folder with no `read`. So is any other path there that
    can't be resolved, such as one that runs on past a file or a broken link. Only a missing
    path in a folder the caller can read is 404, so the answer never says whether a name
    exists. The exception is `search`, which is never refused for its scope.
  - **Listings leave things out.** A folder, or a link whose target, the caller can't read is
    not listed, searched, sized, archived or announced by live reload. Plain files are never
    filtered by rule, only the folder they sit in. A listing of a folder outside the served
    folder, reached with `--follow-external-symlinks`, leaves out the same links back into it.
  - **Every read route** (`meta`, `thumb`, `subtitles`, `vtt`, `zip/list`, `zip/entry`, `download`, `size`, `list`, raw files, `?hash`, WebDAV) runs the same check, so a refused path gives the same 401 or 403 on each. The thumbnail and zip caches are shared, since the check runs before either is used.
  - **Sign in.** Browsers send credentials only after a challenge, so the UI links to
    [`/__serv?login`](#notes-per-route), and `info.signIn` says where. With no user who has a
    password there is nothing to link to.
- **Custom headers**: with `--header`, every response on this page also carries those headers,
  unless it already has a header of that name. That includes the write routes, `/dav` and
  `POST /__serv/download`, where serv itself sends no CORS headers, so a CORS header given with
  `--header` reaches them. It doesn't open them: the write checks (`X-Serv-Write`, `Origin`,
  `Sec-Fetch-Site`, `Host` and auth, for the API routes and for a
  [`PUT` on a file's own path](#put-on-a-files-own-path)) and the `Origin` and `Sec-Fetch-Site`
  checks of the [download form](#download-form) apply whatever headers are added.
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

### The top level

With several folders, `/` is a read-only list of them, with no folder on disk behind it.

- **Reads.** `list`, `search`, `size`, `download`, `GET` and `HEAD` of `/` (with `?raw` and
  `?simple`), and WebDAV `OPTIONS`, `PROPFIND` and `GET` of `/dav/` answer for it. They need
  `read` at `/`, except `search`, and cover only the folders the caller can read. `meta`,
  `subtitles`, `vtt` and `zip/*` answer 404 for `/`, and `?hash` 400.
- **Writes** that would change it get 403 `forbidden` with the message
  `the top level only lists the served folders, so nothing can be changed there`: an upload,
  edit or mkdir in `/`, a rename, move or delete of a served folder, a move or copy into `/`,
  and a WebDAV write verb on `/dav/` or on a served folder. A served folder can be the source
  of a copy. The usual write checks come first, so with writes off it is `write_disabled`, and
  a WebDAV write from a caller who may write nothing is 405.
- **Uploading through `/`.** `path=/&name=Videos/a.mp4` is an upload into `/Videos/`, checked
  there.
- **Raw URLs.** A method other than `GET` or `HEAD` on `/` itself is 405 with
  `Allow: GET, HEAD`.
- **`-d false`** makes it a 404, like any listing.

### Proxy header

With `--auth-header NAME` and `--trusted-proxy`, a reverse proxy that already signs people
in names the caller in the `NAME` header
([setup](auth.md#sign-in-through-a-reverse-proxy)). Without `--auth-header` it is an ordinary
header. The gate checks in this order:

1. The header, with any value, even an empty one, from a peer that isn't a trusted proxy:
   403 `auth_header_refused`, whatever else the request carries, `Authorization` included.
2. `Authorization` present: as under **Basic auth** above. A valid login is that user, signed in by
   password, and a wrong one is 401. The header from a trusted proxy isn't read.
3. No `Authorization`, the header has a value, `--allowed-hosts` isn't set, and the host is
   neither an IPv4 or bracketed IPv6 literal, `localhost` nor a `*.localhost` name: 403
   `host_not_allowed`, whatever the value. A DNS-rebound page can send the header itself. With
   [`--allowed-hosts`](configuration.md#allowed-hosts), an unlisted name has already had this
   answer, and a listed one passes.
4. No `Authorization`, and the header is sent more than once, isn't UTF-8, or isn't exactly
   the name of a declared user (case-sensitive, never split or decoded): 403
   `auth_header_refused`, never anonymous.
5. No `Authorization`, and the header holds a declared user's name: that user, signed in by
   the header.
6. No header, or an empty one: as under **No `Authorization`** above.

A response to a user named by the header carries no `Access-Control-*` header, whatever its
status, preflights included: neither `--cors`'s nor a `-P` upstream's. A proxy that knows people
by their connection adds the header to another site's `fetch`. A header given with `--header` is
still added.

The peer is the other end of the connection, never `X-Forwarded-For`, and a Unix socket is
trusted only with `--trusted-proxy unix`. `/__serv/health` answers whatever the request
carries, and under `/dav` the challenge above comes first. A header sign-in or refusal never
counts toward the failed sign-in lockout, and header sign-ins keep working during one. The
header stays on a request that `-P` passes on.

On this page, **signed in** means either way. Where only a password counts, it says **signed
in by password**: the [raw `PUT`](#put-on-a-files-own-path) door, the [WebDAV](#webdav) write
verbs, and skipping the host check of the [write routes](#write-routes).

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
- `linkTarget` is present only on a symlink that resolves inside the root (with several folders, inside its own folder, or with `--follow-external-symlinks` inside any of them). It is the root-relative path of the final target, with a trailing `/` for a folder (`/` for the root itself), and not URL-encoded. It is omitted, never `null`, on every other entry, on a link leaving the root (listed only with `--follow-external-symlinks`), when the target is not valid UTF-8, when a part of the target path is a dotfile and `--no-dotfiles` is set, when a part matches `--hide`, on a broken link in a write response, in a write response when the caller can't read the target's real location, and in every write response when directory listings are off (`-d false`). A write response for a link leaving the root also describes the link itself, not the outside target. Paths outside the root are never shown. Example: `{ "name": "latest", "path": "/pics/latest", "isSymlink": true, "linkTarget": "/pics/2025/", ... }`.

### Listing

```json
{ "path": "/pics/", "parent": "/", "can": ["read"], "writable": false, "entries": [Entry, ...] }
```

`parent` is `null` at the root, and below it when the caller can't read the parent folder, as asked or at its real location (a folder reached by URL under a closed one). `can` lists the operations the caller has in this folder, in the
order `read`, `upload`, `mkdir`, `rename`, `delete`, `edit`. It is per folder: with `--allow-upload=inbox`,
`/inbox/` and the folders under it list `upload` and every other folder does not. The [top level](#the-top-level) of several folders lists at most `read`, with `writable: false`, and its entries are the folders, never `hidden`, with `parent: null`. A served folder's own `parent` is `/`, or `null` when the caller can't read `/`. It is what both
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
| `unauthorized`    | 401    | basic auth missing or wrong, an anonymous caller lacks a permission and a user is defined, or a caller named only by the proxy header is at a door that needs a password |
| `auth_header_refused` | 403 | the [proxy header](#proxy-header) came from a peer that isn't a trusted proxy, was sent more than once, isn't UTF-8, or names no declared user |
| `host_not_allowed` | 403   | the request's host isn't allowed by `--allowed-hosts`, or the [proxy header](#proxy-header) came under a hostname that isn't listed there |
| `forbidden`       | 403    | a cross-origin [download form](#download-form), a change to the [top level](#the-top-level), the path is outside what serv may serve, the operation isn't allowed (`--allow-*`), the operation isn't allowed in that folder, the folder is pinned, or a rule refuses a caller who can't sign in or is signed in (`read is not allowed at <path>`) |
| `not_found`       | 404    | nothing there after the applicable path permission checks |
| `conflict`        | 409, 412 | the target exists, or a folder isn't empty (409); a folder swapped for a symlink or replaced by something that isn't a folder while a write was running on Unix (`the folder changed during the request`, 409); recursive folder deletion on Windows and other non-Unix platforms, including WebDAV `DELETE` on a folder and `COPY` over a folder (`recursive folder deletion is unavailable on this platform`, 409); an edit's target is a symlink, over 1 MiB, not UTF-8 or has a precompressed copy (409); a resumable upload's `Upload-Offset` isn't what the server holds (409, with the real offset in an `Upload-Offset` header); an upload's or an edit's `If-Match`, `If-None-Match` or `If-Unmodified-Since` doesn't hold (412 with `read` in the target folder, otherwise 409); the name a copy would take is taken, or every numbered name is (409) |
| `timeout`         | 408    | a request body, of an upload or a [download form](#download-form), stalled longer than the body idle timeout |
| `too_large`       | 413    | the upload exceeds `--max-upload`, an edit's text is over 1 MiB (or `--max-upload`), a [download form](#download-form) is over 4 MiB, a subtitle file is over 32 MiB, or a [copy](#write-routes) is of a file over `--max-upload` or a folder with more than 64 GiB of files |
| `unsupported`     | 415    | an archive that is unreadable, encrypted, uses an unsupported compression method, or exceeds the ZIP browsing limits; a [download form](#download-form) that isn't `application/x-www-form-urlencoded`; a WebDAV `MKCOL` with a body |
| `write_disabled`  | 403    | a write route with no write operation on, or a failed write guard |
| `locked`          | 423    | a WebDAV write meets a lock whose token the request doesn't carry, or another user holds it |
| `too_many_locks`  | 507    | `LOCK` when 4096 locks are live |
| `too_many_entries` | 507   | a listing, a Depth-1 `PROPFIND` or a folder download of a folder with more than 100,000 entries; a copy of a folder with more than 1,000,000 entries |
| `internal`        | 500    | unexpected server error                         |
| `bad_gateway`     | 502    | proxy upstream unreachable                      |
| `not_implemented` | 501    | the route isn't built yet; no v1 route returns it |

## Routes

```
GET|HEAD /__serv/health      text/plain "ok"; no login needed
GET|HEAD /__serv?login&next=<path>   401 until signed in, then 303 to next (see below)
GET  /__serv/api/info        {version, rootName, multiRoot?, title?, file: Entry|null, writable, can, auth, user: string|null, signIn: string|null, tls, liveReload, thumbs, readme, ffmpeg, lanUrls[], maxUpload|null, maxEdit, trashExpiry|null, uploadExpiry}
GET  /__serv/api/list?path=&hidden=1   Listing  (also: GET /<dir>/ with Accept: application/json)
GET  /__serv/api/search?q=&path=&limit=&hidden=1   {results:[{path,name,kind,isDir,size,mtime,score,indices[]}], truncated, indexing, filters[]}
GET  /__serv/api/size?path=          {bytes, files, partial}
GET  /__serv/api/meta?path=          {width?, height?, exif: {label: value}|null, orientation?, video?: {codec, width, height, durationMs}}
GET  /__serv/api/subtitles?path=     {tracks:[{path, src, lang|null, label, format: "vtt"|"srt"}]}
GET  /__serv/api/zip/list?path=&prefix=   {prefix, entries:[{name, entry, isDir, size, compressedSize, mtime|null, kind}]}
GET  /__serv/zip/entry?path=&entry=  raw decompressed entry bytes
GET  /__serv/thumb?path=&size=128|256|512   image/jpeg or image/png; images, plus videos and audio cover art with ffmpeg; 404 = no thumbnail
GET  /__serv/vtt?path=               text/vtt (converts .srt)
GET  /__serv/download?path=&format=zip|tar|tar.gz&name=…   a folder, or the named entries in it, as a streamed zip, tar or tar.gz
POST /__serv/download        the same parameters as a urlencoded form -> the same stream
PUT  /__serv/api/fs/upload?path=<dir>&name=<rel name>&onConflict=fail|overwrite|rename   raw body -> Entry
PATCH  /__serv/api/fs/upload?path=<dir>&name=<rel name>&onConflict=...   resumable upload: Upload-Offset + Upload-Length -> 204 + Upload-Offset, or the Entry when complete
HEAD   /__serv/api/fs/upload?path=<dir>&name=<rel name>   204 + Upload-Offset: the bytes held for this upload
DELETE /__serv/api/fs/upload?path=<dir>&name=<rel name>   204: drops the unfinished upload
PUT  /__serv/api/fs/edit?path=<dir>&name=<name>&onConflict=fail|overwrite   UTF-8 text body -> Entry
POST /__serv/api/fs/mkdir   {path, name}         -> Entry
POST /__serv/api/fs/rename  {path, newName}      -> Entry
POST /__serv/api/fs/move    {path, dest}         -> Entry
POST /__serv/api/fs/copy    {path, dest, newName?, onConflict?} -> {entry, copied, failed, stopped}
POST /__serv/api/fs/delete  {path, recursive, trash} -> {ok: true}
GET  /__serv/livereload      text/event-stream (event: reload | css, data: root-relative path, no leading /)
GET  /__serv/livereload.js
GET  /__serv/assets/*file    embedded UI assets
OPTIONS|PROPFIND|GET|HEAD /dav, /dav/, /dav/<path>   WebDAV, with --webdav (see below)
PUT|MKCOL|DELETE|MOVE|COPY|LOCK|UNLOCK|PROPPATCH /dav/<path>   WebDAV writes, for callers signed in by password who may write (else 405)
GET|HEAD /<anything else>    raw files; ?view / ?browse -> UI; ?raw / ?simple -> plain folder listing; ?download -> attachment; ?hash -> SHA-256 hex
PUT  /<path>                 upload to a file's own path, for curl -T: 201 + Location + ETag, or 204 when it replaces (see "PUT on a file's own path")
PATCH /<path>                resumable upload to a file's own path, same door as PUT (see "Resumable uploads"); other methods are 405
HEAD /<path>?upload          where that upload stands: 204 + Upload-Offset, same door as PUT
```

Any other path under `/__serv/` returns 404 `not_found`. A known route called with the wrong
method returns 405 with code `bad_request`.

### Notes per route

- **health**: 200 with the body `ok` and `Cache-Control: no-store`. `HEAD` works too. It never asks for credentials and ignores an `Authorization` header, so it also answers when the header is wrong. Only the exact path is exempt: `/__serv/health/` and every other route are checked as usual. Under a path prefix it is `/files/__serv/health`. With `--random-route` it is under the random route as well, and `/__serv/health` is a 404. Another method gets 405, except `OPTIONS` with `--cors`, which the CORS layer answers first. It says the process answers HTTP, not that the served folder is readable.
- **sign-in** (`GET` or `HEAD /__serv?login&next=<path>`): the exact path `/__serv` with a `login` key. Browsers send credentials only after a 401 with a challenge, and an anonymous visitor never gets one, so the UI's "Sign in" link points here.
  - An anonymous caller gets 401 `unauthorized` with the challenge, always, even with `X-Serv-UI: 1`. A signed-in caller, by password or by the proxy header, gets 303 to `next`, with `Cache-Control: no-store` and an empty body.
  - The URL is at the root of the origin on purpose: a browser reuses the credentials it sent for a challenge for every path at or below the challenged URL's folder, and this one covers the whole origin.
  - With no user who has a password it is 404 `not_found`, like any unknown route (at a closed gate an anonymous request gets the gate's 401 first, without a challenge). Without the `login` key, or with another method, it is 404 too. Under a path prefix it is `/files/__serv?login`, and the `Location` carries the prefix. With `--random-route` it is under the random route, and so is the `Location`.
  - `next` is a root-relative path with its query, without the path prefix, percent-encoded once more to travel in this query. It is decoded once, and must start with `/` and hold no `//`, no backslash and no control character. Anything else, and a missing or empty `next`, goes to `/`. That stops an open redirect: browsers drop tabs and newlines from URLs, so `/%09/evil.example` would otherwise turn into `//evil.example`. Characters a URL can't hold are encoded again in `Location`.
- **info**: `rootName` is the root folder's name, or its full path when it has none. `auth` is true when at least one user is defined.
  With [several or named PATHs](#the-top-level), `multiRoot` is `true` (it is left out otherwise), `rootName` is `serv`, and `can` is `["read"]`, or empty for a caller without `read` at `/`. `writable` still says whether any folder is.
  `user` is the caller's name, from a password sign-in or the [proxy header](#proxy-header), or `null` for an anonymous caller. `signIn` is the URL that starts a sign-in, `/__serv?login` (`/files/__serv?login` under a path prefix), and is `null` unless the caller is anonymous and some user has a password. The UI adds `&next=` and links to it. `info` needs no permission beyond the gate.
  `file` is `null` when serving a folder. When serving a single file it is that file's Entry, with `path` set to `/<name>`, and `rootName` is the served name (the link's name for a symlink).
  `thumbs` is false with `--no-thumbs`. `readme` is false with `--no-readme`. `ffmpeg` is true when ffmpeg was found on PATH; it enables video thumbnails and audio cover art thumbnails.
  `title` is the `--title` text, trimmed and not escaped. It is left out when the flag isn't set. It is a label only: `rootName`, download names and the WebDAV display name don't change.
  `writable` is true when the caller holds a write operation in any folder, even when `can` has none, so the UI loads its write layer when only a subfolder is writable. `can` lists the caller's operations at the root, in the same
  order as a Listing's `can`; each Listing's `can` gives them per folder.
  `lanUrls` is the list the banner prints: IPv4 URLs first, then IPv6 ones when serv listens on IPv6. A Unix socket adds no URL, so the list is empty when serv listens only on sockets. `maxUpload` is in bytes, or `null` when unlimited. `maxEdit` is the most bytes a text file may hold to be edited with [`fs/edit`](#write-routes): 1 MiB, or `maxUpload` when that is smaller. `trashExpiry` is how many seconds the [trash](write-mode.md#trash) keeps a deleted item, or `null` when `--trash` is off and a delete is permanent; every caller gets it. `uploadExpiry` is how many seconds an unfinished [resumable upload](#resumable-uploads) is kept after its last bytes arrived ([`--upload-expiry`](#expiry-and-cleanup)). It is always a number, and every caller gets it. `can` may hold `edit`, always last: `["read", "upload", "mkdir", "rename", "delete", "edit"]`.
  There is no README route. The UI picks the README from the `Listing` entries (so hidden-file and symlink rules apply) and fetches it as a raw file.
- **list**: `path` defaults to `/` and must be a folder; a file gives 400 `bad_request`.
  Dotfiles are listed only with `hidden=1`, and never with `--no-dotfiles`. Names matching
  `--hide` are never listed, with or without `hidden=1`. Folders sort
  first, then natural case-insensitive name order. `--sort` and `--order` don't change this order. Names that aren't UTF-8, broken symlinks,
  and symlinks leaving the root (without `--follow-external-symlinks`) are left out. A folder
  serv can't read gives 403 `forbidden`.
  A folder with more than 100,000 entries is refused with 507 `too_many_entries` (`the folder has more than 100000 entries`), never a shorter list. The count is of every name in the folder, hidden, unreadable and filtered ones included, so `hidden=1` and `--hide` don't change it. The folder is still listed in its parent, and its files are still served by URL.
  With permissions, the caller needs `read` on the folder (401 or 403 otherwise). Child folders the caller can't read are left out, judged at their real location, and so are symlinks whose target they can't read. A link that is left out never shows its `linkTarget`. Plain files are never left out. This also holds in a folder outside the served folder, reached with `--follow-external-symlinks`: a link there that leads back into the served folder is judged at its target. `parent` is `null` when the caller can't read the parent. A folder that is hidden from its parent can still be listed by URL, and has `parent: null`.
- **search**: `q` is required, and a query of only filters (below) counts. An empty query, a decoded query longer than 256 UTF-8 bytes,
  or a query with more than 16 fuzzy search atoms gives 400. Filters don't count toward the 16, but they do count toward the 256 bytes. `limit` defaults to 100 and is
  clamped to 1..1000; a non-number gives 400. `path` scopes results to a folder. A readable
  file scope gives 400.
  `hidden=1` includes dotfiles, and is ignored with `--no-dotfiles`. Names matching `--hide`, and anything under a folder that matches, are never indexed or counted in folder sizes. `indices` are sorted
  char positions within `path` that matched. `indexing` is true, with empty `results`, when
  the first index build takes longer than 300 ms. `truncated` is true when the index hit its
  cap of 1,000,000 entries, not when `limit` cut the results.
  Each hit has `size` in bytes (0 for a folder or when unknown) and `mtime` in epoch ms (0 when unknown or before 1970); a symlink has its target's. `filters` lists the query's tokens that were taken as filters, lowercased and in query order, `[]` when there are none. Sizes and times are as of the last index build, so a file changed in place matches its old values until a rebuild, like a new name. A query that arrives more than 10 seconds after the last build starts one, and is still answered from the old index.
  With permissions, search is never refused for its scope. It returns only the hits the caller can read, judged at their real location (a link hit at its target), and `limit` counts only those. When the caller can't read the `path` folder, the answer is an empty 200, built from the rules and the path as asked without touching the disk, so a missing folder and a closed one look the same. The index itself is shared. Filters run after the read check, so they only ever look at entries the caller can read, and neither `filters` nor `truncated` depends on who is asking.

  **Filters.** A word of `q` (split on spaces) that is exactly one of these filters by size or modified time instead of by name. A filter has no spaces inside, and case is ignored.

  ```
  size-filter = "size:" [ ">=" | "<=" | ">" | "<" | "=" ] number [ size-unit ]
  number      = 1*DIGIT [ "." 1*9DIGIT ]
  size-unit   = "b" | "k" | "kb" | "kib" | "m" | "mb" | "mib" | "g" | "gb" | "gib" | "t" | "tb" | "tib"
  date-filter = ( "newer:" | "older:" ) 1*DIGIT ( "m" | "h" | "d" | "w" | "y" )
  ```

  | Part | Meaning |
  | --- | --- |
  | `>`, `>=`, `<`, `<=`, `=` | Compare the file's size. No operator means `=`, so `size:0` finds empty files. |
  | no unit, `b` | Bytes. A size with a fraction is rounded down to whole bytes. |
  | `k`, `kb`, `kib` | 1024 bytes. |
  | `m`, `mb`, `mib` | 1024² bytes. |
  | `g`, `gb`, `gib` | 1024³ bytes. |
  | `t`, `tb`, `tib` | 1024⁴ bytes. |
  | `newer:N`, `older:N` | Modified within the last N units, or longer ago than that, by the server's clock. |
  | `m`, `h`, `d`, `w`, `y` in a date | Minutes, hours, days, weeks (7 days), years (365 days). |

  - All filters must pass. A combination nothing can satisfy, such as `size:>1gb size:<1mb`, is an empty 200.
  - A word that is not a valid filter, such as `size:big` or `newer:7`, stays part of the name query and is not an error. `'` in front searches for the literal text: `'newer:7d`.
  - A size filter matches files only. A date filter matches files and folders, each by its own modified time.
  - An entry whose metadata could not be read matches no filter, but still matches by name.
  - A number too large to hold counts as the largest possible instead of failing.

  With filters and no name, every `score` is 0, `indices` is empty, and the first filter sets the order: `size:` with `>`, `>=`, `=` or no operator is largest first, `size:` with `<` or `<=` smallest first, `newer:` newest first and `older:` oldest first. Ties go to the shorter path. Negated words (`!tmp`) exclude results but don't change the filter's order, so a name made only of them is ordered this way too. With any other word in the name, the order is the name match's, as without filters.

  Files over 100 MB modified in the last 7 days: `curl 'http://127.0.0.1:8080/__serv/api/search?q=size:%3E100mb+newer:7d'`
- **size**: totals for a folder, recursive, without following symlinks. `path` defaults to
  `/`; a file gives 400. `partial` is true when the walk hit its deadline. Results are cached
  for 30 seconds, per caller. With permissions, `read` on the folder is needed (401 or 403), and subtrees the caller can't read are not counted.
- **meta**: `path` is required. Fields present depend on the kind. Images get `width` and
  `height` when readable, `exif` (an object of display labels, or `null` without EXIF) and
  `orientation` when EXIF has one. Videos get `video` only when ffprobe is on PATH and reads
  the file; its fields can each be `null`. Other kinds return `{}`.
- **subtitles**: same-folder sidecars of a video; `path` must be a file. Tracks without a
  language sort first. `path` and `src` are URL-encoded. A sidecar the caller can't read at its own real location, such as a link into a closed folder, is left out. `src` is a `/__serv/vtt?path=` URL
  for srt, or the raw file URL for vtt. Under a path prefix `src` starts with it
  (`/files/__serv/vtt?path=/v/a.srt`), while `path` and the `path=` value stay root-relative.
- **vtt**: `path` must end in `.srt` or `.vtt` (400 otherwise). Files over 32 MiB give 413
  `too_large`. A successful response sends `Content-Type: text/vtt; charset=utf-8` and
  `X-Content-Type-Options: nosniff`. It applies the raw-file `Content-Security-Policy: sandbox`
  check to the subtitle path. It uses the same `Cache-Control` policy as `zip/entry`.
- **zip/list**: one level under `prefix` (default the archive root). A `prefix` that isn't a
  folder in the archive gives 404. `entry` is the exact name to pass to `zip/entry`. `mtime`
  is `null` when the archive has no time for the entry. Both ZIP browsing endpoints return
  415 `unsupported` when an archive declares more than 200,000 entries, an entry name exceeds
  4 KiB or 64 nonempty path segments, or the archive exceeds the 64 MiB index budget.
- **zip/entry**: `entry` is required. A successful response sends `Content-Length`,
  `Accept-Ranges: none`, and `X-Content-Type-Options: nosniff`. The [raw-file sandbox
  policy](#raw-files) applies to the entry's content type and uses the ZIP file's requested
  and real locations for the access rule checks. Potentially active entries on a writable
  share are sandboxed by default, including with uniform rights.
  Both `zip/entry` and `vtt` send `Cache-Control: no-cache` by default, `no-store` with
  a negative `-c` value, and `max-age=N` with `-c N` for `N >= 0`. With access
  rules or authentication configured, they send `private, max-age=N` for `N >= 0`.
  ZIP entry streams and folder downloads share 16 concurrent stream slots per server.
  When all slots are in use, either endpoint returns a JSON error with status 503,
  code `busy` and `Retry-After: 1`.
- **thumb**: png, jpg, jpeg, gif, webp, bmp, tif, tiff and ico images have thumbnails without ffmpeg. Videos, and
  audio files with embedded cover art, have them when ffmpeg is on PATH. An audio file's thumbnail is its
  front cover, or else its first picture. An audio file without cover art gets 404, as does any other
  file without a thumbnail.
  Any other `size` gives 400. With `--no-thumbs`, every request gets 404.
  Thumbnail responses carry an `ETag`, `Cache-Control: private, max-age=86400`, and
  `X-Content-Type-Options: nosniff`. A matching `If-None-Match` gets 304 with the same headers.
  A source serv can't read gets 404, even if a thumbnail of it is cached.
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
  - With permissions, the caller needs `read` on the folder. The archive leaves out every subfolder, and every symlink to a folder or file, that the caller can't read, judged at the real location (a link to `/people` holds `bob/` only when the caller can read `/people/bob`). Plain files follow their folder.
  - Entry names in every format replace backslashes and control characters with underscores,
    including the top-level folder name in tar and tar.gz.
  - A download reads up to 1,000,000 entries below the chosen folder, including skipped
    entries, and includes entries up to 256 levels below that folder. At most 100,000 entries
    are read from any one folder. A chosen folder over that is 507 `too_many_entries` before the
    download starts. A folder deeper in the tree is only found while walking, so the stream
    fails. When any other limit is exceeded, serv logs the reason and the download stream fails
    too. An archive is never silently short.
  - A file that changes size while it is read is cut, or padded with zeros, to the size in its
    header. A read error mid-file ends the stream early, so the client sees a failed download.
  - **A set of entries.** Repeat `name` to take only some of the folder's own entries. Without
    `name` the archive is the whole folder.

    ```sh
    curl -fOJ 'http://127.0.0.1:8080/__serv/download?path=/photos/&name=a.jpg&name=2025'
    ```

    - A name is one entry's name, not a path, encoded once like any form value (`+` is a space,
      `%2B` a plus). An empty name, `.`, `..`, a name holding `/` or NUL, and a value that isn't
      valid percent-encoded UTF-8 give 400 `bad_request`. A backslash is an ordinary character.
    - The archive has the folder's file name and layout, and holds the named entries only. A
      named folder is included with everything a folder download would take from it. A name sent
      twice counts once.
    - A name that matches nothing in the download is skipped without a trace: a missing entry,
      one hidden by `--no-dotfiles` or `--hide`, a reserved name, a file that can't be opened, a
      link leaving the root (without `--follow-external-symlinks`) or an entry the caller can't
      read. The answer is the same whichever it is, so it never says whether a name exists. When
      nothing matches, the status is still 200 and the archive is empty (a tar holds only the
      `<dir>/` folder). A named folder that can't be opened is included empty, as in a folder
      download.
    - More different names than a folder may hold (100,000) give 400 `bad_request`. The folder's
      limits above count all of its entries, named or not.
  - <a id="download-form"></a>**Download form.** `POST /__serv/download` takes the same
    parameters (`path`, `format`, `name`) as an `application/x-www-form-urlencoded` body, for a
    selection too long for a URL. The query string of a `POST` is ignored. The answer is the
    same as the `GET`'s.

    ```sh
    curl -fOJ -d 'path=/photos/&format=tar.gz&name=a.jpg&name=b%20c.jpg' \
      http://127.0.0.1:8080/__serv/download
    ```

    - It only reads: it needs what the `GET` needs, with no write flag and no `X-Serv-Write`.
    - An `Origin`, when sent, must match the request's host, and a `Sec-Fetch-Site`, when sent,
      must be `same-origin` or `none`. Anything else is 403 `forbidden`. It gets no CORS
      headers, even with `--cors`, and neither does a preflight that asks about `POST`.
    - Another `Content-Type` is 415 `unsupported`. Parameters such as `charset` are allowed.
    - A body over 4 MiB is 413 `too_large`, one that isn't UTF-8 is 400 `bad_request`, and one
      that stalls longer than the body idle timeout is 408 `timeout`.
    - These checks come in that order, after `-d false` and single-file mode (404) and before
      the parameters are read.
- **livereload**: both routes return 404 `not_found` without `--live-reload`. Changes are
  debounced for 100 ms into one event. The event is `css` when every changed file is a
  `.css`, else `reload`. Upload temp files and `.serv-trash` are ignored, and so is a path with a name that `--hide` matches or that `--no-dotfiles` excludes, so its name is never sent. With `--live-reload`, served HTML
  gets `<script src="/__serv/livereload.js">` before `</body>`; under a path prefix the
  `src` starts with it (`/files/__serv/livereload.js`). The script finds the event stream
  next to itself, so it works under any prefix. With permissions, each subscriber's event is built from the changed paths of the batch it can read, so a change under a folder it can't read is never sent, and a batch with none left sends nothing.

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
  - **Rules.** The same entries as `list`. The order is `list`'s, unless `--sort` or `--order` is set. Then it is that order, with folders first and ties in name order. `kind` orders by the text of the browser's Kind column. The plain order matches the browser's, except for some names and labels with symbols or accented letters. `hidden=1` adds dotfiles, and the links in `?raw` keep it. `--no-dotfiles`, `--hide`, symlinks and basic auth apply as for `list`. With `-d false` the request takes the fallback chain, so 404 by default. A folder serv can't read gives 403 `forbidden`, as a JSON error, and a folder with more than 100,000 entries gives the same 507 `too_many_entries` JSON error as `list` (so does `Accept: application/json` on a folder URL). Both send `Cache-Control: no-cache` and `X-Content-Type-Options: nosniff`.
  - **Shell.** The UI shell carries a `<noscript>` link to `?raw`. It is a relative link, so it works under any path prefix. With `--title` the shell's `<title>` is that text, HTML-escaped. Otherwise it is `serv`. With `--sort` or `--order` it also carries `<meta name="serv-sort" content="date desc" />`, with the content as `<key> <order>` in the flags' words (`name`, `size`, `date` or `kind`, then `asc` or `desc`). It is left out for `name asc`, so the shell is unchanged without the flags.
- `?download` adds `Content-Disposition: attachment`.
- A file serv can't read gets 404 on `GET`, and also on `HEAD` and on a request that would be a 304.
- **Permissions on raw files.** The **Permissions** convention above applies to the file, to a folder page and to `?raw` and `?simple`. A signed-in caller sees what its rules allow, so two callers can get different answers at one URL.
  - **`Cache-Control: private`.** With `-c N` (a non-negative number), a response to a signed-in request, by password or by the proxy header, is `private, max-age=N`, and an anonymous one is `max-age=N`, so a shared cache can't hand one caller's file to another. `no-cache` and `no-store` are unchanged.
  - **`Content-Security-Policy: sandbox`.** Writable shares sandbox potentially active raw
    pages by default, including when all callers have uniform rights, such as anonymous
    `--allow-upload`. The sandbox blocks scripts and live reload and isolates the page from
    the file browser's saved upload state.
    - **Trusted sites.** Read-only shares permit scripts as usual. A writable share that
      explicitly sets [`--trusted-static-site`](configuration.md#trusted-static-sites) also
      permits them when rights are uniform. With nonuniform rights, trusted mode keeps the
      sandbox where someone can upload, edit or rename with fewer than all operations at the
      file, or fewer rights in any rule than someone who can open it. serv checks both the
      requested path and the real location.
    - **Responses.** The policy applies to file headers on 200, 206, 304 and `HEAD`, including
      index pages, default extensions, precompressed siblings, downloads, WebDAV reads, SPA and
      custom 404 pages, and ZIP entries. The UI shell and `?hash` have their own headers.
    - **Inert types.** Regular images other than SVG, audio, video, fonts and PDFs keep their
      usual rendering.
  - **Files opened in place of the one asked for** (`index.html` for a folder, the `-e` file, a `-g` or `-b` sibling, the `--spa` file, `404.html`) are checked at their own real location. One the caller can't read counts as missing, so the next step of the fallback chain runs. A `.br` or `.gz` sibling that is a link into a closed folder is not used, and the plain file is sent.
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
  they go to the proxy when the path doesn't exist. `PUT` is the exception when
  [the raw `PUT` door](#put-on-a-files-own-path) is on: it saves the file, `PATCH` resumes an
  [upload](#resumable-uploads), and the `Allow` of the other methods says `GET, HEAD, PUT, PATCH`.
  With the door on, `HEAD /<path>?upload` is the upload's offset, not the file's headers.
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

1. A write operation must be on somewhere: `--write`, an `--allow-*` flag with or without a folder, or an `[[access]]` rule that grants a write operation.
2. The caller must hold the route's operation (`upload`, `edit`, `mkdir`, `rename` or `delete`)
   in some folder. For `move`, the guard accepts `rename` in any rule, or both `delete` and
   `upload`, which can come from different rules. For `copy`, it accepts `upload` or `mkdir` in
   any rule. A refusal is 403 `forbidden`, or 401
   `unauthorized` for an anonymous caller when a user is defined. This check runs before the
   body is read. The checks on the actual paths are under [Folder limits](#folder-limits).
3. The header `X-Serv-Write: 1` must be present.
4. An `Origin` header, when sent, must match the request's host: scheme defaults aside,
   the same host and port as `Host` (or the URI authority on HTTP/2). No `Origin` passes.
5. For a request that isn't signed in by password, the host must be an IPv4 or bracketed IPv6 literal, `localhost`,
   or a `*.localhost` name, compared case-insensitively with the port and a trailing dot
   dropped. It comes from `Host`, else the URI authority; none at all fails. This blocks DNS
   rebinding, where an attacker's hostname resolves to serv and so looks same-origin. It covers every
   anonymous write, with or without users defined. A caller named by the
   [proxy header](#proxy-header) is held to the same rule on every request, reads included, before
   any route runs. A password sign-in is safe, because browsers bind basic credentials
   to the hostname. With [`--allowed-hosts`](configuration.md#allowed-hosts) set, this
   guard is skipped: a request whose host isn't an IP literal, a localhost name or a listed name was
   already answered 403 `host_not_allowed`. So a listed hostname passes, the subdomains of a wildcard
   entry included.

They never get CORS headers, even with `--cors`. That holds for a [`PUT` on a file's own path](#put-on-a-files-own-path) and its preflight too.

At startup, `--write` or any `--allow-*` flag, with or without a folder, on a non-loopback address
(a Unix socket counts as local) refuses to run without a login (`--auth`, or `--username` and
`--password`), unless `--unsafe-open-write` is given. The same holds for an `[[access]]` rule or `--anonymous` that grants `anyone` a write operation.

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
  - **The temp file** is `.serv-upload-<id>.part` in the target folder. It is never listed or
    served (see [Resumable uploads](#resumable-uploads)). If serv is killed mid-upload it stays, and
    the next start removes it (whatever the rules grant) once it is older than `--upload-expiry`.
  - **Refused names.** A first segment of `__serv` (or `dav` with `--webdav`), in `path` or at the
    start of `name`, gives 403 `forbidden` (`that name is reserved for serv`), because those
    routes shadow the folder. A request with a `Content-Range` header gives 400 `bad_request`
    (`partial uploads are not supported`), because it would save a fragment as the whole file.
    To send a file in pieces, use [`PATCH`](#resumable-uploads).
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
  - **Preconditions and `ETag`.** `If-Match`, `If-None-Match` and `If-Unmodified-Since` are
    honoured, and the `200` carries an `ETag`. See [Preconditions](#preconditions).
  - **File mode.** With `--upload-mode`, the file gets that mode before it moves into place, so it
    never appears under its final name with another mode. It applies to every `onConflict` value:
    a numbered copy gets it, and so does a file that replaces another. Folders created from
    `name`, and by `mkdir`, follow the umask. Without the flag the umask decides. If the mode
    can't be set, the answer is 500 `internal` and the file is not created; folders created from
    `name` stay.
- **edit**: saves a text file, for the browser's editor and New file. It needs `edit` in the folder
  and nothing else: no `upload`, `delete` or `mkdir`. `path` defaults to `/` and must be a folder.
  `name` is required and is one name, with no `/`, so an edit never creates a folder. The body is
  UTF-8 text of at most 1 MiB (or `--max-upload`, when smaller). It is read in full and checked
  first, then goes through the upload code: a temp file moved into place when complete, the same
  folder rules, guards and refused names. It is narrower than `upload` on purpose, so `edit`
  alone is not a way to put arbitrary files on the disk. A `PUT` with no `If-Match` and the
  default `onConflict=fail` is a New file.
  - **`onConflict`** is `fail` (the default) or `overwrite`. `rename` is 400 `bad_request`
    (`onConflict must be fail or overwrite`), and so is any other value. `overwrite` replaces
    with `edit` alone, with no `delete`. A normal save is `overwrite` with `If-Match: <etag>`; a
    forced save, such as after a 412, is `overwrite` with no `If-Match`, which also works when the
    file was deleted meanwhile. `overwrite=1` is not read.
  - **Answers** 200 with the `Entry` and an `ETag`, for a new file and a replaced one, so the
    editor can use the tag for its next save.
  - **Limits.** A `Content-Length` or a body over the cap is 413 `too_large`, before anything is
    written. A body that isn't UTF-8 is 400 `bad_request`. A `name` that is missing or holds `/`
    is 400 `bad_request`.
  - **The target.** An existing name must be a regular file that is itself UTF-8 text of at most
    1 MiB, else 409 `conflict` with a message that says which: a folder has the name, the file is
    a symlink (a write never follows a link, so a save would turn it into a regular file), the
    file is over 1 MiB, or the file isn't UTF-8. A symlink whose target is missing, or leaves the
    served folder, is refused by the path checks as 403 `forbidden`, as for an upload. With
    `--gzip` or `--brotli`, a file that has a precompressed sibling a `GET` could serve is
    409 `conflict` too, because the editor would load the sibling's text and a saved file would
    never show. The checks run before the preconditions, so a request that is a 409 anyway stays
    409.
  - **Preconditions.** `If-Match`, `If-None-Match` and `If-Unmodified-Since` are honoured as for
    `upload`. See [Preconditions](#preconditions).
  - **File mode.** A replaced file keeps its permission bits (the low nine, so a script stays
    executable; setuid, setgid and sticky are dropped), in place of `--upload-mode`. A new file
    gets `--upload-mode`, or the umask decides. serv also tries to give the new file the old
    file's owner and group (it can when it runs as root, or as a member of that group). When it
    can't keep the group, the group permission bits are cleared and the owner and other bits stay,
    so a `0660` file never ends up open to a group it wasn't meant for. The owner may still become
    serv's user, and hard links break, as when an upload replaces a file. The part file is renamed
    over the old one, so a crash never leaves half a file. Unix only.
  - **Not the raw `PUT`.** A [`PUT` on a file's own path](#put-on-a-files-own-path) stays an
    upload: it needs `upload`, and `edit` alone doesn't open it.
- **Missing paths.** Write routes check the requested operation on the path as asked and at its
  real location before returning 404. For a missing folder, serv resolves the deepest existing
  ancestor and checks the rule for the resulting path, including the missing segments. A refusal
  gives the usual 401 or 403.
- **Upload and edit conflicts.** A caller without `read` at either the requested or real target
  folder gets 409 `conflict` with `the target can't be written` for a refused name collision,
  an existing target that can't be edited, a folder that changed during the request, or a failed
  precondition. A caller with `read` at
  both locations gets the detailed responses.
- **A folder that changed.** On Unix, a write opens the folder it was checked in from the root
  without following a symlink and changes entries only through it. A folder on the way that was
  swapped for a symlink, or replaced by something that isn't a folder, after the check
  gives 409 `conflict` (`the folder changed during the request`), and nothing is written
  elsewhere. A folder that was moved away before the write reached it gives 404, and one moved
  after it was opened finishes the write in its new place. This covers every write route and the WebDAV verbs, and it happens only when
  something changes the tree at the same moment. On Windows and other non-Unix platforms the
  checks are by name.
- **mkdir**: `name` is a single segment. An existing name gives 409.
- **rename**: within the same folder, never replacing anything: an existing `newName` gives
  409. A case-only rename works on case-insensitive filesystems.
- **move**: `path` goes into the folder `dest`, which is a folder, not the new full path. The
  entry keeps its name, and `dest` works with or without a trailing `/`. Both are percent-encoded
  root-relative paths, and `/` is the root. The `Entry` is the moved one: its `path` is the decoded
  path in `dest`, as requested (`/dest/doc one.txt`), so a `dest` that is a symlink to a folder in
  the root is reported as asked, though the entry lands in the real folder. A move never replaces
  anything: the name is checked just before the move, like `rename`, so a request that takes the
  same name in that instant can still win the race. On Unix the move acts inside the source and
  destination folders opened without following a link, so a folder swapped meanwhile is a 409
  (`the folder changed during the request`):
  - A name already taken in `dest` (a file, folder, symlink or broken link) gives 409
    `conflict`, and so does a `dest` that is the folder the entry is already in.
  - A folder moved into itself or its own subtree gives 400 `bad_request`, and so does a `dest`
    whose requested path is the entry or goes through it (`{"path": "/link", "dest": "/link/"}`
    with a link to a folder), because that path stops existing once the entry has moved. A
    missing `path` or `dest` gives 404 after the permission checks. A `dest` that is a file
    gives 400, with or without a trailing `/`.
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
  - `move` checks [move permissions](#folder-limits) at the source and in `dest`, both as asked and
    at their real locations. `can` has no separate `move` field.
- **copy**: `path`, a file or a folder, is copied into the folder `dest`. `path` and `dest` are
  percent-encoded root-relative paths, as for `move`, and `dest` works with or without a trailing
  `/`. `newName` is the copy's name, one plain name that isn't percent-encoded; without it the
  copy keeps the source's name. `onConflict` is `fail` (the default) or `rename`, and anything
  else, `overwrite` included, is 400. The copy runs the same code as WebDAV
  [`COPY`](#move-and-copy), so every file is uploaded and every folder made as by `mkdir`. For
  what this looks like in the browser, see [Copy and duplicate](write-mode.md#copy-and-duplicate).
  - **Never replaces anything**, and never needs or uses `delete`. A name already taken in
    `dest` (a file, folder, symlink or broken link), the source's own included, gives 409
    `conflict` with `the name is taken in the destination`, with or without `read` in `dest`.
  - **Numbering.** With `onConflict: "rename"` a taken name gets the first free number from 1 to
    9999. A file is numbered as an upload is (`photo (1).jpg`, `a.tar (1).gz`, `.env (1)`), a
    folder at the end (`photos (1)`, `v1.2 (1)`). So `dest` set to the source's own folder makes a
    duplicate. When every number is taken it is 409 `conflict` (`too many copies of that name`,
    or for a file without `read` in `dest`, `the target can't be written`). A numbered name over
    255 bytes is 400.
  - **What is copied.** The tree as a listing shows it to the caller, dotfiles included unless
    `--no-dotfiles` is set. Unlike WebDAV, macOS probe names (`.DS_Store`, `._x`) are copied too.
    Names that `--hide` or `--no-dotfiles` hide, unfinished uploads, the trash folder, folders the
    caller can't read and links a listing leaves out (broken, or leading out of the root without
    `--follow-external-symlinks`) are skipped silently, and are not in `failed`.
  - **Symlinks** are never followed or made. A source that is a symlink is 403
    (`symlinks can't be copied`), and a link inside the tree is a failed entry. A broken link is
    404 as the source, as for a read. A source that
    resolves outside the root, and a `dest` that leads out of it through a link, are 403, even
    with `--follow-external-symlinks`.
  - **Into itself.** A `dest` that is the source folder or inside it, by the names as asked or
    after symlinks, is 400 `bad_request` (`can't copy a folder into itself`). The root as source
    is 400 (`the root can't be copied`), and a `dest` that is a file is 400.
  - **Limits.** A folder with more than 1,000,000 entries (files, folders and links) is 507
    `too_many_entries`, and one with more than 64 GiB of files is 413 `too_large`, both with
    nothing copied. `--max-upload` and `--upload-mode` apply to every copied file: a `path` that
    is a file over `--max-upload` is 413, and such a file inside a folder is a failed entry.
  - **Answer.** `200` when everything copied. `207` when the top entry was made but something
    below it failed or the copy stopped early. Any error status means nothing was copied. Both
    success statuses have the same body:

    ```json
    {
      "entry": { "name": "photos (1)", "path": "/backup/photos (1)/", "isDir": true },
      "copied": { "files": 2, "folders": 1 },
      "failed": [
        { "path": "/photos/latest", "isDir": false, "status": 403, "message": "symlinks are not copied" }
      ],
      "stopped": false
    }
    ```

    `entry` is the new [`Entry`](#entry) in full (shortened here), under its final name and with
    its path in `dest` as requested. A folder's `mtime` is the one it has once filled.
    `copied` counts what was made, the top entry included. In `failed`, `path` is decoded and
    root-relative with no trailing `/`. It is the source's path for a link, a folder that can't be
    read, a change or the size limit, and otherwise the path the copy would have had (a file serv
    can't open included). `status` and `message` say why:

    | `message` | `status` |
    | --------- | -------- |
    | `symlinks are not copied` | 403 |
    | `the folder can't be read`: the folder itself may have been made, empty | 403 |
    | `<op> is not allowed in <folder>`: a [folder rule](#folder-limits) refused a folder or file | 403 |
    | `not allowed`, for example a file serv can't open | 403 |
    | `the source changed while it was being copied` | 403 or 409 |
    | `the name already exists`: something appeared in the new folder during the copy | 409 |
    | `the file is larger than --max-upload` | 413 |
    | `the copy reached its size limit`: the tree grew after it was counted | 507 |
    | `the copy failed` | the status of the error, such as 500 |

    `stopped` is true when the copy ended early, at 1,000 failed entries or because the tree grew
    past a limit, so there can be entries that are neither copied nor in `failed`.
  - One request does one copy. A client that goes away stops it, even partway through a file:
    what was copied stays, and nothing is left of the unfinished file.
  - Errors: 400, 401 or 403 (the guards, the [folder rules](#folder-limits), a reserved or
    hidden `newName`), 404 (a `path` or `dest` that is missing or hidden), 409, 413, 507 and 500,
    as above.
- **delete**: permanent, unless `--trash` is on. `recursive` defaults to false. With `recursive: false`, an empty folder
  can be deleted and a non-empty folder gives 409 (`the folder isn't empty; pass recursive`).
  On Unix, a recursive delete refuses a folder that contains hidden names. It removes entries
  through open folders, and before each folder is removed it checks that the name still holds the
  folder it emptied, else 409 and the entry is left. A local process can still put a different
  empty folder at that name in the instant before the removal; see
  [write mode](write-mode.md#write-mode). On Windows and other
  non-Unix platforms, `recursive: true` on any folder gives `409 Conflict`
  (`recursive folder deletion is unavailable on this platform`), even if the folder is empty.
  A symlink loses only the link.
  `trash` is optional and defaults to false. Send `true` when the user was told the entry goes to
  the trash: a server running without `--trash` then answers 409 `conflict` (`serv isn't running
  with --trash, so this delete would be permanent; nothing was deleted`). With `--trash`, or
  with `trash` absent or false, the field changes nothing.
  With `--trash`, the entry is moved to the [trash](write-mode.md#trash) in one rename, with the
  same checks and the same answers. It also gives 409 `conflict` when the entry is on a different
  filesystem than the trash folder (`this is on a different filesystem than the trash folder, so
  it can't be deleted while --trash is on`), is a folder that holds another filesystem, such as a
  mount (`this folder holds another filesystem, such as a mount, so it can't be deleted while
  --trash is on`; a bind mount of the same filesystem can't be detected), is a mount point or in use (`this is in use or is a
  mount point, so it can't be moved to the trash`), is in a folder more than 128 levels below the
  root (`this is nested too deeply to move to the trash`), or `.serv-trash` isn't a folder (`the
  trash folder (.serv-trash) is not a folder, so nothing can be deleted while --trash is on`).
- **`.serv-trash`** is reserved at any depth, ignoring ASCII case, with or without `--trash`. It
  is never listed, served, searched, counted in a size or archived. A request for it is a 404,
  and a new name of that shape is a 403 `forbidden` (`that name is reserved for serv`).
- The root can't be renamed, moved or deleted (400). With `--no-dotfiles`, new dotfile names give
  403 `forbidden`, and with `--hide`, so do new names that match a pattern (`the name matches a --hide pattern`). Renaming, moving or deleting an existing hidden entry, or writing under a hidden folder, gives 404. JSON bodies are limited to 64 KiB; a bigger or malformed one gives 400.

#### `PUT` on a file's own path

`curl -T` works without knowing the API: a `PUT` on a raw file path is a second door into the same
code as `upload`. It is exactly the `upload` request with `path=/` and `name=<the decoded URL
path>`, so every rule of `upload` applies unchanged: the upload switch, `--allow-mkdir` for new
folders, [folder limits](#folder-limits), `--upload-mode`, `--max-upload`, `--no-dotfiles`,
`--hide`, the temp file and the overwrite rule. The URL names the file the way a `GET` does: empty
and `.` segments are dropped, `..` is a 400, and a path that ends in `/` is a 400 (`curl -T` adds
the file name itself when the URL ends in `/`).

```sh
curl -u me -T notes.txt http://192.168.1.20:8080/inbox/notes.txt
curl -u me -T notes.txt http://192.168.1.20:8080/inbox/        # curl adds notes.txt
curl -u me -T notes.txt -H 'If-None-Match: *' http://192.168.1.20:8080/inbox/notes.txt   # never replace
curl -u me -T notes.txt 'http://192.168.1.20:8080/inbox/notes.txt?onConflict=rename'      # keep both
```

**When it is on.** There is no flag. All four must hold, and they are fixed while serv runs:

- A user with a password is defined (`--auth`, `--username` and `--password`, `--auth-file` or
  `[[user]]`). Users declared only for the [proxy header](#proxy-header) don't turn it on.
- Some rule grants `upload` to someone (`--write`, `--allow-upload`, or an `[[access]]` rule). Another
  write operation alone, such as `--allow-mkdir`, doesn't turn it on: every `PUT` would be a 403.
- There is no `-P` proxy. A `PUT` on a missing path belongs to the upstream, and the upstream's
  CORS answers are never turned into a write here.
- The root is a folder, not a single file.

When any of them fails, nothing changes: the answer is the 405 `bad_request` with
`Allow: GET, HEAD`, or the proxy with `-P`. The `--path-prefix` and `--random-route` are stripped
first, as for every route, so a `PUT` outside them is the usual 404 before auth.

**Read, edit, save back.** Fetch the bytes the file really holds. With `--live-reload`, a `GET` of
an HTML file carries the injected `<script src=".../livereload.js">` tag (`?download`, `?raw` and
`Range` don't turn it off), so saving that response back with `PUT` would write the script into
the file. Read the file for editing from `/dav/<path>` with `--webdav` (`curl
http://host/dav/page.html`), which serves the bytes on disk. `If-Match` still takes the `ETag` of the plain
`GET`: it only names the file, whatever the body.

**Guards, in order.** Each failure is before the body is read, so a client that sent
`Expect: 100-continue` never gets `100 Continue` and never sends the file.

1. A write operation is on somewhere, else 403 `write_disabled`.
2. The caller must be **signed in by password**, else 401 `unauthorized` (with the challenge a browser needs,
   by the same rule as everywhere). This holds even with `--anonymous`, and even in a folder
   where a rule gives `anyone` `upload` (the drop box). Only a valid `Authorization: Basic` counts: a
   name from the [proxy header](#proxy-header), a cookie or a wrong password doesn't. A proxy's
   sign-in is ambient, like a cookie: the browser sends it with requests that other sites start.
3. The caller must hold `upload` in some folder, else 403 `forbidden`.
4. An `Origin`, when sent, must match the request's host (guard 4 above). `null` and another site
   or port are refused.
5. A `Sec-Fetch-Site`, when sent, must be `same-origin` or `none`. `same-site` and `cross-site` are
   refused.
6. The folder limits, as for `upload`.

A refusal in 4 or 5 is 403 `write_disabled` (`cross-origin writes are refused`). There is no
`X-Serv-Write` header to send: a form can't make a `PUT`, and a cross-origin `PUT` from a script
needs a CORS preflight, which serv never approves. serv itself never sends CORS headers on a raw `PUT` or its `OPTIONS` preflight, even with `--cors`,
and the preflight is a 405, so a browser fails it. (A CORS header you add with `--header` goes on
every response, this one included, but it can't turn the 405 preflight into an approval.) curl sends neither `Origin` nor
`Sec-Fetch-Site`, so it passes. Because serv has no session and no cookie, a browser could
replay a cached login on its own for another site, which is why 4 and 5 are there. A browser
request from the same origin is allowed. A request with no password sign-in has nothing for DNS
rebinding to use: it is a 401 whatever the host.

**Status codes.**

| Case | Status | Code | Notes |
| ---- | ------ | ---- | ----- |
| New file | 201 | | `Location: <prefix>/<encoded path>`, `ETag`, and the [Entry](#entry) as JSON |
| Existing file replaced | 204 | | `ETag`, no body |
| `?onConflict=rename`, name taken | 201 | | `Location` and the `Entry` carry the numbered name |
| Existing file, caller lacks `delete`, or `?onConflict=fail` | 409 | `conflict` | As `upload` |
| A folder has that name | 409 | `conflict` | Same message as for a file when the caller lacks `read` in the target folder |
| Not signed in by password | 401 | `unauthorized` | Also for a caller named by the [proxy header](#proxy-header), and for wrong credentials, even at an open gate |
| Holds `upload` nowhere, or the folder or `mkdir` refuses | 403 | `forbidden` | |
| Foreign or `null` `Origin`, or `Sec-Fetch-Site` that isn't `same-origin` or `none` | 403 | `write_disabled` | |
| `..`, bad percent-encoding, a path ending in `/`, a bad `onConflict` | 400 | `bad_request` | |
| `Content-Range` sent | 400 | `bad_request` | `partial uploads are not supported`: a range would save a fragment as the whole file, so `curl -C -` is refused. `upload` refuses it the same way. A file sent in pieces goes through [`PATCH`](#resumable-uploads) |
| Over `--max-upload` | 413 | `too_large` | From `Content-Length` before the body, or while it streams |
| A precondition fails | 412 with `read` in the target folder, otherwise 409 | `conflict` | See [Preconditions](#preconditions) |
| The first segment, once decoded, is `__serv` (or `dav` with `--webdav`), ignoring ASCII case (`__SERV`, `Dav`) | 403 | `forbidden` | `that name is reserved for serv`. The router shadows those folders, so a file saved there could never be read back; `/%5F%5Fserv/x.txt` is the same name. `upload`, `mkdir`, `rename` and `move` refuse these names in the destination |
| The door is off | 405 | `bad_request` | `Allow: GET, HEAD` |

`PUT /dav/...` with `--webdav` is not this door: `/dav` is [WebDAV](#webdav), whose `PUT` has its own rules (a missing parent is 409, locks apply).

`onConflict` defaults to `overwrite` here (`PUT` means replace), which still acts as `fail` for a
caller without `delete`. The query takes `fail` or `rename` as well. `overwrite=1` is not read.
A new file is the 201 with the `Entry` as its body, so a script can read the final name after
`onConflict=rename`.

##### Preconditions

`upload`, `edit` and a raw `PUT` honour the request's `If-Match`, `If-None-Match` and
`If-Unmodified-Since`, in the order of RFC 9110 (section 13.2.2: `If-Match` first, else
`If-Unmodified-Since`, then `If-None-Match`). They are compared with the `ETag` a `GET` of the file
sends, and each route sends it back: the `204` and `201` of a raw `PUT`, and the `200` of `upload` and `edit`.
So a client can read a file, edit it and save it with `If-Match`, and use the returned `ETag` for
the next save.

- `If-Match` uses strong comparison, so a `W/` tag never matches, and `*` means "the file exists".
- With `--gzip` or `--brotli`, a `GET` may send the tag of a precompressed sibling (`a.txt.gz`) in
  place of the file's own. Either tag counts as the file's: the precondition accepts the file's
  tag or the tag of any `.br` or `.gz` sibling a `GET` could serve to that caller, whatever the
  `Accept-Encoding` of the `PUT`. A sibling the caller can't read isn't counted.
- `If-None-Match` uses weak comparison, and `*` means "nothing is there": `-H 'If-None-Match: *'`
  creates a file and never replaces one.
- `If-Unmodified-Since` compares whole seconds. An unparsable date is ignored.
- A failure is 412 `conflict` with `the file changed, or the precondition doesn't hold` for callers
  who can read the target folder. Without `read` it is 409 `conflict` with `the target can't be written`.
  The check runs after the other conflict checks, before the body is read, and again just before
  the file moves into place. The file is left as it was and no temp file remains.
- `If-None-Match: *` is atomic. Of two uploads racing for one free name, exactly one wins and the
  other gets the precondition failure. `If-Match` is checked again just before the move, but a small
  window between that check and the move remains, so it is not a lock.

#### Resumable uploads

A large upload survives a dropped connection or a laptop that went to sleep. The client sends the
file with `PATCH` and a byte offset. serv keeps what arrived in a hidden partial file, and the client
asks where it stands and sends only the rest. The partial becomes the real file when every byte is
there. It is a small scheme of its own, not tus: `Upload-Offset` and
`Upload-Length` mean what they mean in tus and the IETF resumable-upload draft, but serv doesn't
claim either protocol.

**Two doors**, like `upload` and `PUT`:

```
PATCH  /__serv/api/fs/upload?path=<dir>&name=<rel name>&onConflict=fail|overwrite|rename   (X-Serv-Write: 1)
HEAD   /__serv/api/fs/upload?path=<dir>&name=<rel name>                                     204, Upload-Offset  (X-Serv-Write: 1)
DELETE /__serv/api/fs/upload?path=<dir>&name=<rel name>                                     204                 (X-Serv-Write: 1)
PATCH  /<path>[?onConflict=fail|overwrite|rename]    the file's own path; onConflict defaults to overwrite, as PUT
HEAD   /<path>?upload                                the file's own path; the bare key only, as ?hash
```

- **The API door** is what the web UI uses. It works wherever `upload` does, including anonymous
  `--write` on localhost or on a host listed in `--allowed-hosts`, and its `HEAD` and `DELETE` need the
  `X-Serv-Write: 1` header like `PATCH`.
- **The raw door** is for curl. It exists exactly when [the raw `PUT` door](#put-on-a-files-own-path)
  does, and follows its [guards](#put-on-a-files-own-path): a caller signed in by password, no foreign `Origin` or
  `Sec-Fetch-Site`, and no CORS headers, even with `--cors`. With the door off, `PATCH` is the usual
  405 (`Allow: GET, HEAD`, or the `-P` proxy) and `?upload` is an ordinary query string, so `HEAD`
  answers for the file itself. `?upload=1` is an ordinary query string with the door on too. The raw
  door has no `DELETE`: its partials expire (see [Expiry](#expiry-and-cleanup)). `PATCH /dav/...`
  is the 405 of [WebDAV](#webdav), which has no resumable uploads.

Everything not listed here is exactly as for `upload` (API door) and a raw `PUT` (raw door): `path`,
`name`, `onConflict`, `overwrite` needing `delete`, `mkdir` for new folders, [folder limits](#folder-limits),
[preconditions](#preconditions), `--upload-mode`, `--max-upload`, `--no-dotfiles`, `--hide` and the
refused names. `PATCH`, `HEAD` and `DELETE` all need `upload`; there is no new permission.

##### Headers

Numbers are plain decimal bytes. A header is sent once: a repeated one is a 400.

| Header | On | Meaning |
| ------ | -- | ------- |
| `Upload-Offset: <n>` | `PATCH`, required. Also a response header (see below) | Position in the file of the first byte of this body. |
| `Upload-Length: <n>` | `PATCH`, required | The size of the whole file. The upload is complete when the server holds this many bytes. serv keeps no other metadata about the upload. |
| `Upload-Token: <token>` | `PATCH`, `HEAD`, `DELETE`. Required for anonymous callers, optional for signed-in callers. | It identifies a resumable upload. Anonymous callers must send 16–64 characters from `[A-Za-z0-9._-]`. Signed-in callers can send 1–64 characters from the same set. |

The partial belongs to the caller (anonymous, or one user, however they signed in), the folder, the final name and the token.
Generate a cryptographically random token for each new upload and reuse it on every request for
that upload, as the web UI does. Keep the token private, since anonymous callers use it to identify
their upload. A signed-in caller who omits the token has one tokenless partial per folder and name.

##### `PATCH` answers

| Case | Status | Headers | Body |
| ---- | ------ | ------- | ---- |
| Bytes stored, file not complete | 204 | `Upload-Offset: <held>`, `Cache-Control: no-store` | none |
| Complete, API door | 200 | `Upload-Offset: <total>`, `ETag` | the [Entry](#entry) |
| Complete, raw door, new file | 201 | `Upload-Offset: <total>`, `Location`, `ETag` | the Entry |
| Complete, raw door, file replaced | 204 | `Upload-Offset: <total>`, `ETag` | none |
| `Upload-Offset` is not what the server holds | 409 `conflict` | `Upload-Offset: <held>` | `the upload is at byte <held>`. Answered before the body is read, or when another request moved the offset while this body arrived. A nonzero offset into a folder that doesn't exist yet is this 409 with `Upload-Offset: 0`, and creates no folder |
| The name is taken, the folder has the name, or there are too many copies | 409 `conflict` | no `Upload-Offset` | As `upload`. Answered before the body is read, and again at completion when the name was taken meanwhile. The partial stays |
| A precondition fails | 412 `conflict` with `read` in the target folder, otherwise 409 `conflict` | | As `upload`. Checked on every `PATCH` and again at completion |
| Anonymous caller sends no `Upload-Token` or one shorter than 16 characters | 400 `bad_request` | | `anonymous resumable uploads need an Upload-Token of at least 16 characters`. Also applies to resumable `HEAD` and `DELETE`. |
| `Upload-Offset` or `Upload-Length` missing, repeated or not a number (a sign or any other non-digit counts), a bad `Upload-Token`, `Upload-Offset` past `Upload-Length`, a body longer than `Upload-Length` allows, or a `Content-Range` | 400 `bad_request` | | A `Content-Length` that is too long is refused before the body is read. Without one, the first byte past `Upload-Length` is refused and never written |
| `Upload-Length` over `--max-upload` | 413 `too_large` | | Before the body is read. It is the whole file's size that counts, not this body's |
| Guards, permissions, the path, a reserved or hidden name | 401, 403 or 404 | | As `upload` and a raw `PUT`, before the body is read |
| The connection drops mid-body | none | | The bytes that arrived stay in the partial |

A client tells "stored" from "complete" by `Upload-Offset == Upload-Length`: on the raw door both can
be 204, and only the complete one has an `ETag`.

- **Compare and append.** A chunk is stored only when `Upload-Offset` is the number of bytes held, checked and written under one lock per partial. A dead connection can leave a handler running for a while; when it and the client's retry both write, one wins and the other gets the 409 with the real offset and carries on from it.
- **Chunks.** Any number of sequential `PATCH`es work. Each starts where the last ended, and the one that reaches `Upload-Length` completes the file. A client can also send the rest in a single `PATCH`. The web UI sends 8 MiB per `PATCH`.
- **An empty body is allowed.** At the right offset it stores nothing. At `Upload-Offset == Upload-Length` it completes the file, which is how a zero-byte file is uploaded (`Upload-Length: 0`, `Upload-Offset: 0`) and how a client retries a completion that failed with a 409 or 412, with another `onConflict` and without sending the bytes again.
- **Completion** is the code of `upload`: the folder rules, `onConflict`, the preconditions and `--upload-mode` are checked again, and the partial is moved into place in one step, on the same filesystem. On Unix the move is made inside the target folder opened without following a link, so a folder swapped for a link meanwhile is a 409 (`the folder changed during the request`). With `--upload-mode` the partial is created private (0600) and gets the mode before it moves.
- **A lost answer.** When the last `PATCH` of an upload that sent a token is answered but the answer never arrives, `HEAD` says `Upload-Offset: <total>` and an empty `PATCH` at that offset gets the same answer again, for 10 minutes (the last 1024 such uploads are kept). This holds only while the placed file is still there: a regular file of that size under the name it was placed at. Once it has been deleted, moved or replaced by one of another size, serv forgets the answer, `HEAD` says `Upload-Offset: 0` and the upload starts again. Without a token nothing is remembered, so a new upload of that name is a new upload.

##### `HEAD` and `DELETE`

- **`HEAD`** answers 204 with `Upload-Offset: <held>` and `Cache-Control: no-store`: the bytes the server holds for this caller, name and token, or 0 when there is none, including when the target folder doesn't exist yet. It runs the guards and the folder checks of `upload`, but not the conflict checks, and it creates nothing, so a taken name still answers with the partial's offset.
- **`DELETE`** (API door only) answers 204 whether or not a partial existed. It removes only that caller's partial for that name and token, and never a finished file. The web UI sends it when an upload is canceled.

##### Client flow

1. `PATCH` from offset 0, or `HEAD` first when resuming.
2. When sending in pieces: after a 204 whose `Upload-Offset` is below `Upload-Length`, send the next `PATCH` from that offset.
3. On a network error: wait, `HEAD`, then `PATCH` the rest, or the next piece, from the `Upload-Offset` it gave.
4. On a 409 with `Upload-Offset`: continue from that offset.
5. Done when an answer's `Upload-Offset` equals `Upload-Length`.

With curl on the raw door (`-T -` streams the rest of the file from standard input), generate
a token once per new upload and save it for retries:

```sh
size=$(stat -c %s big.iso)
tok=$(openssl rand -hex 16)   # reuse this value on every retry of the same upload
off=$(curl -u me -sI -H "Upload-Token: $tok" 'http://192.168.1.20:8080/inbox/big.iso?upload' | awk 'tolower($1)=="upload-offset:"{print $2+0}')
tail -c +$((off + 1)) big.iso | curl -u me -X PATCH -T - \
  -H "Upload-Token: $tok" -H "Upload-Offset: $off" -H "Upload-Length: $size" http://192.168.1.20:8080/inbox/big.iso
```

Run the `off=` and `tail` lines again after an interruption to continue. The web UI sends a file in pieces of
8 MiB, one `PATCH` each and one after the other, each from the `Upload-Offset` of the answer before it, with a
random token for each new upload. A file of up to 8 MiB is one `PATCH`. The web UI starts each retry with a
`HEAD`, retries a network error, 408, 429, 499, 502, 503 and 504 after 1, 2, 4, 8, 15 and then 30 seconds (the
`online` event cuts the wait short and drops the request in flight), counts a request that gets no answer as a
network error (30 seconds for a `HEAD`; for a `PATCH`, 5 minutes while no byte of it is reported sent, as when
it waits in the browser for a free connection, 30 seconds without progress once sending has started, and
5 minutes once its piece is all sent), re-syncs on a 409 with an `Upload-Offset` (a 409 that keeps repeating
with no progress is shown as a failure, never as a name conflict), frees the partial with a `DELETE` on Cancel
and on Skip, and gives up after 10 failures in a row with no progress (progress means the server holds more of
the file than it did at any earlier point of the attempt). The row shows `Resuming…` meanwhile, and also during
the first `HEAD` of an upload continued after a reload. The token stays with the queue item, so Retry and the
Overwrite, Skip and Keep both choices continue the same upload.

The web UI also keeps the token in `localStorage`, so that a reload, a closed tab or a browser restart doesn't
lose it:

- **Entry.** The key is `serv:upload:` followed by the JSON of `[path prefix, user, folder, name, size, lastModified]`, with `user` `null` for an anonymous caller. The value is `{"token": "...", "at": <ms>}`, where `at` is the browser's time of the last save.
- **Saved** when the upload starts, not while it waits in the queue, and again as it progresses, at most once a minute, or once every quarter of `uploadExpiry` when that is shorter. A file of 0 bytes is not remembered.
- **Reused.** Queuing the same file again takes the stored token and starts with a `HEAD`. An answer of `Upload-Offset: 0` starts from the beginning, with no error. Within one page, one queue item holds a key. Queuing the file again while that item has failed moves its token to the new item, and a retry of the failed one is then a new upload. While that item is waiting, uploading or on a name conflict, a second one gets a token of its own and is not remembered. So does an item that is retried after another has taken its key.
- **Removed** when the upload finishes, is canceled or skipped, when a failed item is cleared from the queue, or when it is older than `uploadExpiry` (24 hours if `info` didn't give one) plus the time between two saves above, which is checked when its file is queued again and at the first upload of a page.
- **Kept** after a failure, on a name conflict, and when the browser itself ends the request. In that last case the row shows `Canceled`.

##### Expiry and cleanup

- **Where it lives.** The partial is `<target folder>/.serv-upload-<32 hex>.part`, next to where the file will land. It is never listed, served, searched, counted in a size, archived, sent in a [WebDAV](#webdav) listing or reported by live reload, whatever `hidden=1`, `--no-dotfiles` and `--hide` say. A request for its URL is a 404, and an `upload`, `mkdir`, `rename` or `move` to a name of that shape, ignoring ASCII case, is a 403. A symlink with that name is never followed.
- **Expiry.** `--upload-expiry <DURATION>` (`SERV_UPLOAD_EXPIRY`, config key `upload-expiry`) says how long an unfinished upload is kept. The default is `24h`. A duration is a whole number with an optional `s`, `m`, `h` or `d` (a bare number is seconds); `0` and `1.5h` are refused at startup. A partial is removed when it was last written that long ago, so every chunk starts the time again.
- **The sweeper** runs when the root is a folder. At start it walks the root once, without following links and looking at no more than 1,000,000 entries, or each of [several folders](configuration.md#serve-several-folders) once, with that limit for each. It registers every leftover `.serv-upload-*.part` (that includes the temp file of a one-shot upload that a killed serv left behind) and removes the expired ones, whatever the rules grant; an error, such as a read-only mount, is ignored. When some rule grants `upload`, it then checks the registered ones every quarter of the expiry (at least every 250 ms, at most every 60 s), skips one that is being written, and removes only regular files. A partial created while serv runs is registered as it is created.

#### Folder limits

`--allow-upload=inbox` and the four other switches with a folder give each folder its own set of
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
| `upload` (`PUT`, and `PATCH`, `HEAD` and `DELETE` of a [resumable upload](#resumable-uploads)) | `upload` in the target folder: `path` plus the folders in `name` | `mkdir` in the parent of each new folder. `onConflict=overwrite` acts as `fail` unless `delete` holds in the target folder. `rename` needs nothing more. All of it is checked before the body is read |
| `edit` | `edit` in the target folder: `path` | Nothing else: no `upload`, `delete` or `mkdir`. Checked after the body is read, which is capped at 1 MiB. Only the caller's right to `edit` somewhere (guard 2) is checked before it |
| `mkdir` | `mkdir` in the folder `path` | |
| `rename` | `rename` in the folder that holds the entry | The pinned check below |
| `move` | `rename` at both ends when they share a rule. Across rules, `read` and `delete` at the source and `upload` at `dest`, plus `mkdir` at `dest` for a folder | Both ends are checked as asked and at their real locations. Crossing a rule boundary in either case requires the cross-rule permissions at both locations. The pinned check below still applies |
| `copy` | `read` at the source; `upload` in `dest` for a file, `mkdir` for a folder | The source is checked as asked and at its real location, and so is `dest`. Below a folder, each new folder needs `mkdir` in its parent and each file `upload` in its folder, else it is a failed entry. `delete` is never needed |
| `delete` | `delete` in the folder that holds the entry | The pinned check below |

A refusal is 403 `forbidden` with the message `{op} is not allowed in {folder}` (401 `unauthorized` instead, for an anonymous caller when a user is defined), for example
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

With `--webdav`, `/dav`, `/dav/` and `/dav/<path>` are a WebDAV mount of the root folder, class 2 (`DAV: 1, 2`): `/dav/a.txt` is `<root>/a.txt`. Everyone who may read can list and download. A caller signed in by password who may write can also create, save, rename, move, copy, delete and lock, so Finder, Windows, rclone and davfs2 work as a drive. Without the flag none of this exists, and `/dav/...` is an ordinary file path. It follows the same rules as the rest of serv for path safety, auth, permissions, `--no-dotfiles`, `--hide` and symlinks, and every write goes through the same code as the [write routes](#write-routes). Errors are the JSON [Error](#error) bodies; only a 207 has an XML body.

With [several folders](configuration.md#serve-several-folders), `/dav/` is a collection whose
children are the folders the caller can read, with the display name `serv`, and everything below
applies inside `/dav/<name>/`. Write verbs on `/dav/` or on a served folder itself, destinations
included, are 403, while `OPTIONS` still answers from the rules.

### The write door

The write verbs (`PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`, `LOCK`, `UNLOCK`, `PROPPATCH`) are open to a caller when all of these hold:

- Some rule grants a write operation, so serv is not read-only.
- The caller is **signed in by password**. An anonymous caller never writes over WebDAV, even with no user defined and `--write` on localhost, and even where a rule gives `anyone` `upload`, and neither does a caller named by the [proxy header](#proxy-header). With a user who has a password, a request under `/dav` without `Authorization` is a 401 anyway. This is the same line as the [raw `PUT`](#put-on-a-files-own-path) door.
- The caller holds a write operation in some rule.

For every other caller, and with write mode off, `/dav/` behaves exactly as a read-only mount: these methods are a 405 with `Allow: OPTIONS, GET, HEAD, PROPFIND` and `DAV: 1`.

For a caller the door is open to, each write verb runs the guards of the raw `PUT` door, before it reads the body: signed in by password, the verb's operation grants held somewhere (see [MOVE and COPY](#move-and-copy)), the `Origin` the same as the host when sent, and `Sec-Fetch-Site` `same-origin` or `none` when sent (else 403 `write_disabled`). There is no `X-Serv-Write`, since WebDAV clients can't send it. `--cors` adds no headers under `/dav`, so a cross-origin page never gets a preflight approved.

### Methods

| method | needs | response |
| ------ | ----- | -------- |
| `OPTIONS` | nothing | 200 for any path under `/dav`, without touching the filesystem. `DAV`, `Allow` and `MS-Author-Via: DAV` depend on the caller, see [OPTIONS](#options). `Content-Length: 0` |
| `PROPFIND` | `read` | 207 `Multi-Status` with an XML body; see [PROPFIND](#propfind) |
| `GET`, `HEAD` on a file | `read` | The raw file: `Range`, `ETag`, `Last-Modified` and conditional requests work as for [raw files](#raw-files) |
| `GET`, `HEAD` on a folder | `read` | 302 to the same folder in the web UI, such as `/dav/a/` to `/a/` |
| `PUT` | `upload` in the folder, plus `delete` to replace a file; or `edit` | 201 new or 204 replaced, with the `ETag`; see [PUT](#put) |
| `MKCOL` | `mkdir` | 201; see [MKCOL and DELETE](#mkcol-and-delete) |
| `DELETE` | `delete` | 204; a folder goes with everything in it |
| `MOVE` | Same [move permissions](#folder-limits) as `fs/move`, plus `delete` on a destination it replaces | 201 or 204; see [MOVE and COPY](#move-and-copy) |
| `COPY` | `read` on the source, `upload` per destination file, `mkdir` per destination folder, plus `delete` on a destination it replaces | 201, 204 or 207; see [MOVE and COPY](#move-and-copy) |
| `LOCK`, `UNLOCK` | any write operation at the path or in its folder; for a `Depth: infinity` lock on a folder, in the folder itself | 200, 201 or 204; see [Locking](#locking) |
| `PROPPATCH` | `read` on the path and any write operation at the path or in its folder | 207 where every property is refused; see [PROPPATCH](#proppatch) |
| anything else | | 405 `bad_request`. The request body is never read, and `--write` changes nothing |

Each permission is checked at the path as asked and at its real location after symlinks, as for the matching [write route](#write-routes), so a folder's own rule, a [pinned folder](#folder-limits) and `--hide` apply as they do there. A refused one is the same 401 or 403 as there.

Every 405 under `/dav` carries the `Allow` of [OPTIONS](#options) for that caller and path.

A path that doesn't exist is a 404 JSON error. It never falls through to `--spa`, `-P`, `404.html` or the built-in 404 page.

### OPTIONS

The answer depends on the caller and the path and never touches the disk. With the write door closed it is the read-only answer: `DAV: 1` and `Allow: OPTIONS, GET, HEAD, PROPFIND`.

With the door open, serv looks at what the caller holds at the path as asked and in the folder above it, and lists:

| verb | listed when |
| ---- | ----------- |
| `PUT` | `upload` or `edit` |
| `MKCOL` | `mkdir` |
| `DELETE` | `delete` |
| `MOVE` | `rename` at the path or its parent, or `delete` there and `upload` anywhere |
| `COPY` | `upload` or `mkdir` anywhere, since the destination can be anywhere |
| `LOCK`, `UNLOCK`, `PROPPATCH` | any write operation |

`OPTIONS` never touches the disk, so it can't tell a file from a folder: `LOCK` is listed when some lock could be taken there, which for a folder means a `Depth: 0` lock. A default (`Depth: infinity`) lock on a folder needs more, see [Locking](#locking). `PROPFIND` knows the kind, so its `supportedlock` follows that stricter rule.

`DAV: 1, 2` is sent exactly when `LOCK` is listed. So a caller who may write only in `/drop` gets `DAV: 1` at `/dav/`, which makes Finder mount the root read-only: mount `/dav/drop/` instead. Inside `/dav/drop/` the answer is `DAV: 1, 2`.

### PUT

`PUT /dav/<path>` saves the body as a file. It is the upload code of `fs/upload`, so `--upload-mode`, `--max-upload`, [folder limits](#folder-limits), hidden names and atomic placement are the same.

- **Permission.** `upload` in the folder, and `delete` to replace an existing file. A caller who lacks `upload`, or lacks `delete` for a file that exists, but holds `edit` there saves it as an [`fs/edit`](#write-routes): the body must be UTF-8 text of at most 1 MiB, an existing target must be an editable text file, and the file keeps its mode. Without `edit`, the upload's own refusal is the answer.
- **Empty files and locks.** Finder and Windows create an empty file first, then lock it and write the content. A `PUT` that carries the token of the caller's own lock on the file may replace a zero-byte regular file with `upload` alone. The file is checked again just before the move: if it gained content meanwhile (the `fs/*` routes and the raw `PUT` ignore locks), or was swapped for another file, the `PUT` is 409 and keeps it.
- **No folders are created.** A missing parent folder is 409; `MKCOL` it first.
- **Query and headers.** `?onConflict=fail` or `?onConflict=rename` works as on the raw door (the default is `overwrite`, which acts as `fail` without `delete`). `If-Match`, `If-None-Match` and `If-Unmodified-Since` use the same [precondition responses](#preconditions) as an upload. `Content-Range` is 400 `partial uploads are not supported`, and so is a URL ending in `/`. Without a `Content-Length`, `X-Expected-Entity-Length` (what Finder sends with a chunked body) counts as the declared size against `--max-upload`, which is a 413 before the body is read.
- **Answer.** 201 for a new file, with `Location` (the `/dav` URL) and `ETag`, and an empty body; 204 for a replaced one, with `ETag`.
- **Refused names.** A first segment of `__serv` or `dav`, and any `.serv-upload-*.part` or `.serv-trash` name, matched without regard to ASCII case, is 403 `forbidden`, so `PUT /dav/dav/x` is refused though `GET /dav/dav/x` reads. macOS probe names are 403 too, see [Hidden files and symlinks](#hidden-files-and-symlinks).

### MKCOL and DELETE

- **`MKCOL`** creates one folder, as `fs/mkdir` does: 201 with `Location`. A name that exists, files included, is 405; a missing parent 409; a request body 415 `unsupported`; a reserved or probe name 403.
- **`DELETE`** removes a file, or a folder with everything in it, as `fs/delete` with `recursive` on: 204. A symlink goes alone, never its target. With `--trash` it is moved to the [trash](write-mode.md#trash) instead, with the same extra 409s as [`fs/delete`](#write-routes). A missing path is 404, the mount root 400, and a [pinned folder](#folder-limits) 403. `Depth` on a folder must be `infinity` or absent (else 400); on a file it is ignored. Locks on the path, and below it, are dropped.

### MOVE and COPY

Both take a `Destination` header with an absolute URI or an absolute path under this server's `/dav` (and its path prefix). A full URI is compared with the request's host: the `Host` header, or the URI authority when there is none (HTTP/2), as is the `If` header's tagged resource. A missing or unreadable header is 400, another host or a path outside `/dav` is 502 `bad_gateway`. The destination's folder must exist (409, though a source that is missing is 404 first), a reserved or probe name is 403, and so is a destination that is the source. The `Overwrite` header is `T` (the default) or `F`, anything else is 400. With `F` an existing destination is 412 and nothing changes. With `T` the destination is replaced, which needs `delete` there: a file over a file is one atomic rename, anything else removes the destination first. A file that replaces a folder is written in full before the folder is removed. Nothing is removed for a copy that can't happen, so a `COPY` whose source is missing or over `--max-upload`, or whose client has gone, leaves the destination as it was. Once something has been removed to make way for a file, the file is placed even if the client has gone. A folder is filled after what it replaces is removed, so a client that goes away then leaves what was copied. A `MOVE` whose source is missing is 404 even when the destination's folder is missing too.

**`MOVE`** is `fs/move` with a name of its own, so it renames, moves or both in one call (a case-only rename works). The [same permissions as `fs/move`](#folder-limits) apply, including the pinned-folder check. The request guard accepts `rename` in any rule, or both `delete` and `upload`, which can come from different rules. `Depth` on a folder must be `infinity` or absent (else 400). It stays on one filesystem (400 across two). 201 when the destination is new, 204 when it replaced one. Locks on the source go with it, and so do those of a destination it replaced.

**`COPY`** copies a file or a folder tree, built only from the upload and `mkdir` code, so every file is written to a `.serv-upload-*.part` file and moved into place, and the destination's rules, `--upload-mode` and `--max-upload` apply per file. A source needs `read`, as asked and for real. `Depth: 0` on a folder copies the folder alone, `infinity` or absent copies the tree, and `1` is 400.

- **Walked like a listing.** Names that `--hide` or `--no-dotfiles` hide, macOS probe names, and folders the caller can't read are skipped silently, since reporting them would leak their names.
- **Never follows symlinks.** A source that is a symlink is 403. A symlink inside the tree is a failed entry (403), and so is a folder swapped for a link while the copy runs. On Unix each source folder is opened without following a link and its files are opened in it, so a file that was swapped for a link, turned into a folder or removed after it was listed is a failed entry (409, `the source changed while it was being copied`) and its target is never read. A source outside the shared root is 403, and so is a destination that holds the source or lies inside it. A pinned destination folder can't be replaced (403).
- **Caps.** A tree over 1,000,000 entries (files, folders and links) is refused up front with 403, and nothing is copied. A tree that grows past it while copying stops with a 507 entry. A file over `--max-upload` is a 413 entry. At most 1,000 failed entries are collected, then the copy stops. A client that disconnects stops it, even partway through a file: what was copied stays, and nothing is left of the unfinished file.
- **Answer.** 201 with `Location` when the destination is new, 204 when it replaced one, and when every entry copied. When some entries under the top one failed it is a `207` with one `<D:response>` per failure (an `href` and a status), the rest having been copied. The failure is reported at the source URL when the source failed (a symlink, the entry cap) and at the destination URL otherwise. A failure of the top entry itself is a plain error status.
- **Locks** on a destination that is replaced stay on the path, since it keeps its name.

### Locking

Exclusive write locks only, in memory: they are lost when serv restarts. A `shared` scope or any lock type but `write` is 400.

- **`LOCK`** takes a lock with a `lockinfo` body of at most 64 KiB (413). The answer is a `<D:prop><D:lockdiscovery>` body (its `lockroot` ends in `/` for a folder, as the folder's URL does) and a `Lock-Token: <opaquelocktoken:...>` header: 200 on an existing path, 201 on a missing one, which `LOCK` creates as an empty file through the `PUT` code (so it needs `upload`, or `edit`, in the folder; `mkdir` alone is 403, and a new file takes `--upload-mode`). A lock on an existing file, or a `Depth: 0` lock on a folder, needs only a write operation in the folder holding it, no `read`, so an upload-only caller can finish a save. A `Depth: infinity` lock on a folder blocks every write inside it, so it needs a write operation in that folder itself: with a rule that gives the caller nothing there, the lock is 403 even where the folder above lets them upload. The owner is kept as text, at most 1024 bytes (else 400).
- **Depth.** `0` locks the path, `infinity` (the default) also everything below it, and `1` is 400.
- **Timeout.** `Timeout: Second-N` is honoured up to 3600 seconds, using the first usable entry. With no header the lock lasts 600 seconds, and `Infinite` is 3600. An expired lock is gone, and nothing leaks.
- **Refresh.** `LOCK` with no body and the caller's own token in `If` restarts the clock: 200 and no `Lock-Token` header. With no `If` it is 400, and a token that isn't a live lock of the caller's on that path is 412.
- **Limits.** At most 4096 live locks (then 507 `too_many_locks`). A path a lock already covers is 423, and so is a second `LOCK` by the same owner.
- **`UNLOCK`** takes `Lock-Token: <token>` and answers 204. A missing or malformed header is 400, a token that names no lock on that path 409, and another user's lock 403.
- **Whose token.** A token counts only for the caller who took it, so another user's write is 423 even with it. That matters because every token shows in `lockdiscovery`, which any reader of the path can ask for.
- **Keys.** A lock is keyed by the path as asked, so a symlinked alias of a file is a second key.
- **Scope.** Locks bind only the `/dav/` verbs. The `fs/*` routes and the raw `PUT` and `PATCH` doors ignore them.

**What a request must prove.** Every write verb checks the locks that cover what it changes. A lock on the path itself matters to `PUT` and `PROPPATCH` on an existing file. A verb that creates or removes a member (`PUT` on a new name, `MKCOL`, `LOCK` on a missing path, `DELETE`, a `MOVE` source and destination, a `COPY` destination) also meets a lock on the folder directly above it. `DELETE` or `MOVE` of a folder meets every lock below it. Each lock found needs its token in the `If` header, else the answer is 423 `locked`.

**`If` header.** The full RFC 4918 grammar is read: tagged and untagged lists, `Not`, state tokens and `[etag]` conditions. An untagged list is about the request URL, so a locked `MOVE` or `COPY` destination, or a locked file inside a folder being deleted or moved, needs a tagged list. A malformed header, or more than one `If` line, is 400. When no list holds, the answer is 412. Only then are the locks checked, and a missing token is 423.

### PROPPATCH

Properties are not stored. `PROPPATCH` answers 207 with one response for the path, where every property the body names gets a `403 Forbidden` propstat, so the answer never claims that anything was set. Windows sends one after every save and davfs2 for the executable bit, and a 405 there fails the save in some clients. It needs `read` on the path (404 when it is missing) and a write operation at the path or in its folder, so the Windows flow needs `read` and `upload`, while Finder's works with `upload` alone. The body is at most 64 KiB (413), and one that isn't a `propertyupdate` is 400. The lock gate applies to the path.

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
| `supportedlock` | one exclusive write `lockentry` when the caller could `LOCK` there with the default depth (see [OPTIONS](#options) and [Locking](#locking)), else empty | same |
| `lockdiscovery` | the live locks that cover the resource, taken on it or above it, with `locktoken`, `owner`, `depth`, `timeout` and `lockroot`. Empty when none | same |

A reader sees the locks that exist but an empty `supportedlock`. Any property the response can't give, such as an unknown name, another namespace, or `getcontentlength` on a folder, comes back in a second `propstat` with `HTTP/1.1 404 Not Found`. That includes names listed under `include`. `propname` lists only the properties that apply. A property of a different namespace is echoed as `<name xmlns="ns"/>`.

**Response.** `207` with `Content-Type: application/xml; charset=utf-8`, `Cache-Control: no-cache` and `X-Content-Type-Options: nosniff`. A folder at Depth 1 is streamed, with no `Content-Length`, so memory doesn't grow with the folder size. A folder with more than 100,000 entries is refused first with 507 `too_many_entries`, as a JSON error, before the 207 starts; Depth 0 on it still answers. If the folder grows past that while the answer is streaming, the body ends with an error. A folder asked for without its trailing slash is answered, not redirected, with `Content-Location` set to the slash form. Conditional headers are ignored.

### Hrefs and names

- Every `href` is absolute-path, starting with `/dav` (`/files/dav` under a path prefix, and so are `Content-Location`, `Location` and the redirect to the UI), and percent-encoded per UTF-8 byte: everything except letters, digits, `-`, `_`, `.` and `~` is escaped. Folders end with `/`.
- XML text is escaped, and characters XML can't hold are replaced with U+FFFD.
- Names that aren't UTF-8 are left out of listings.

### Hidden files and symlinks

- Dotfiles are served and listed by default, and hidden and refused (404) with `--no-dotfiles`. With `--hide`, names matching a pattern are hidden and refused (404) the same way. A symlink with a visible name that points into a hidden folder is still listed and served, and only its `linkTarget` is withheld.
- **Permissions.** `GET`, `HEAD` and both `PROPFIND` depths need `read` on the path as asked and at its real location, as for [raw files](#raw-files). At Depth 1 a child folder the caller can't read, and a symlink whose target it can't read, is left out of the answer. Plain files are never filtered by rule. A missing path where the caller can't read is refused, not 404. The write verbs' own permissions are in [Methods](#methods).
- Symlinks follow the file server's rules: one that leaves the root is 403 on GET and left out of listings unless `--follow-external-symlinks` is on, and a broken one is 404 and left out. `DELETE` and `MOVE` act on the link, and `COPY` never follows one.
- Names that macOS probes for never exist on the share: `.DS_Store`, `._*`, `.localized`, `.Spotlight-V100`, `.Trashes`, `.fseventsd`, `.TemporaryItems` and `.metadata_never_index*`. They are always 404 on GET, HEAD and PROPFIND, and never listed. A folder with one of these names is unreachable too. A verb that would create one (`PUT`, `MKCOL`, `LOCK` on a missing path, a `MOVE` or `COPY` destination) is 403 instead, and a `COPY` skips them. Finder asks for them constantly, so the request log shows many harmless 404s, and a Finder copy of a file with extended attributes may complain about its `._*` sidecar. OPTIONS and the 405 methods skip this filter.

### Status codes

| status | when |
| ------ | ---- |
| 200 | `OPTIONS`; `GET` or `HEAD` on a file; `LOCK` on an existing path, or a refresh |
| 201 | `PUT`, `MKCOL`, `MOVE` or `COPY` made something new, with `Location`; `LOCK` created a file |
| 204 | `PUT`, `MOVE` or `COPY` replaced something; `DELETE`; `UNLOCK` |
| 206, 304, 416 | `GET` with `Range`, a matching `If-None-Match`, or an unsatisfiable `Range` |
| 207 | `PROPFIND`; `PROPPATCH`; a `COPY` where some entries failed |
| 302 | `GET` or `HEAD` on a folder |
| 400 | a bad path, `Depth`, `Overwrite`, `Destination`, `If` or `Lock-Token` header, a bad XML body, `Content-Range` on a `PUT`, a shared lock, `DELETE` or `MOVE` of a folder with a `Depth` other than `infinity` |
| 401 | basic auth missing or wrong. With a user who has a password, any request under `/dav` without `Authorization` is 401 with the challenge, `OPTIONS` included, even when the gate is open to anonymous callers, because WebDAV clients send credentials only after a challenge |
| 403 | `Depth: infinity` on a `PROPFIND`; a symlink out of the root; a folder serv can't read; a rule that refuses a signed-in caller (`read is not allowed at <path>`), or an anonymous one when no user is defined; a failed write guard (`write_disabled`); a refused [proxy header](#proxy-header) (`auth_header_refused`); a pinned folder; a reserved or probe name; a `MOVE` or `COPY` onto the source or inside it; a `COPY` over the entry cap; `UNLOCK` of another user's lock |
| 404 | nothing there, a probe name, a dotfile with `--no-dotfiles`, or a name matching `--hide` |
| 405 | the write verbs for a caller the door is closed to; `MKCOL` on a name that exists; any other method |
| 409 | a missing parent folder (`PUT`, `MKCOL`, `LOCK`, `MOVE`, `COPY`); the name is a folder; `onConflict=fail`; a folder swapped for a link or replaced by a non-folder during the request on Unix (`the folder changed during the request`; a folder moved away is a 404); an upload or edit precondition fails without `read` in the target folder; `UNLOCK` with a token that names no lock on the path |
| 412 | an `If` header that doesn't hold; `If-Match`, `If-None-Match` or `If-Unmodified-Since` on a `PUT` with `read` in the target folder; `Overwrite: F` on an existing destination; a refresh of a lock that isn't the caller's |
| 413 | a PROPFIND, PROPPATCH or LOCK body over 64 KiB; a `PUT` over `--max-upload`; a `COPY` entry over it |
| 415 | `MKCOL` with a body |
| 423 | a lock covers a path the verb changes and its token isn't in `If`, or another user holds it; `LOCK` on a path a lock covers |
| 502 | the `Destination` of a `MOVE` or `COPY` is on another host or outside `/dav` |
| 507 | more than 4096 live locks; a Depth-1 `PROPFIND` of a folder with more than 100,000 entries (`too_many_entries`); in a `COPY` 207, a tree that grew past the entry cap |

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
curl -i -X OPTIONS -u me http://127.0.0.1:8080/dav/
curl -X PROPFIND -u me -H 'Depth: 1' http://127.0.0.1:8080/dav/
curl -u me -H 'Range: bytes=0-99' http://127.0.0.1:8080/dav/notes.txt

# write (needs a login and a rule that grants the operation)
curl -u me -T report.pdf http://127.0.0.1:8080/dav/inbox/report.pdf
curl -u me -X MKCOL http://127.0.0.1:8080/dav/inbox/2026/
curl -u me -X MOVE -H 'Destination: /dav/inbox/2026/report.pdf' http://127.0.0.1:8080/dav/inbox/report.pdf
curl -u me -X COPY -H 'Destination: /dav/backup/inbox/' -H 'Overwrite: F' http://127.0.0.1:8080/dav/inbox/
curl -u me -X DELETE http://127.0.0.1:8080/dav/inbox/2026/

# lock, write under the lock, release
curl -si -u me -X LOCK -H 'Timeout: Second-300' \
  -d '<?xml version="1.0"?><D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>' \
  http://127.0.0.1:8080/dav/inbox/notes.txt
curl -u me -T notes.txt -H 'If: (<opaquelocktoken:TOKEN>)' http://127.0.0.1:8080/dav/inbox/notes.txt
curl -u me -X UNLOCK -H 'Lock-Token: <opaquelocktoken:TOKEN>' http://127.0.0.1:8080/dav/inbox/notes.txt
```
