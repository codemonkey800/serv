# How serv works

This is an overview for contributors. For usage, see the [README](../README.md). For the JSON API, see [`api.md`](api.md).

serv is a Rust server built on [axum](https://github.com/tokio-rs/axum) and [tower-http](https://github.com/tower-rs/tower-http), with a [SolidJS](https://www.solidjs.com/) web UI. At build time, `build.rs` runs Vite on `web/` and embeds the output in the binary with [rust-embed](https://github.com/pyrossh/rust-embed). At runtime, everything comes from one process with no files on disk besides the ones you serve, an optional thumbnail cache and, while an upload is unfinished, its hidden `.serv-upload-*.part` file in the folder it is going to. With `--trash`, deleted entries also stay in `.serv-trash` inside the served folder until they expire.

```mermaid
flowchart LR
  client["Browser or curl"] --> log["Request log"]
  log --> prefix{"Inside the<br/>path prefix?"}
  prefix -->|"no"| outside["404, or 301 for<br/>the bare prefix"]
  prefix -->|"yes, prefix stripped"| layers["Middleware<br/>gate, CORS, compression"]
  layers --> router{"Path starts<br/>with /__serv/?"}
  router -->|"yes"| api["JSON API, thumbnails,<br/>zip, live reload, writes"]
  router -->|"/dav/ with --webdav"| dav["WebDAV<br/>read, and write verbs<br/>for writers signed in<br/>by password"]
  dav --> safe
  router -->|"PUT or PATCH on a file path,<br/>door on"| write["Write code<br/>upload, 201 or 204"]
  router -->|"any other request"| safe["safe_path<br/>resolve inside root<br/>(the root may be one file)"]
  safe --> found{"What is it?"}
  found -->|"file"| raw["Raw bytes<br/>Range, ETag, compression"]
  found -->|"file + ?view"| shell["Embedded web UI"]
  found -->|"folder"| index["index.html,<br/>else embedded web UI"]
  found -->|"nothing"| fallback["--spa, then -P proxy,<br/>then 404.html, then 404"]
  shell -.->|"fetches"| api
  index -.->|"fetches"| api
```

A request goes through these steps:

1. **Middleware.** The request log, the path prefix, basic auth, CORS and compression wrap the router, in that order. The log sees the path as received, but writes the `--random-route` secret as `***` in every format. The `default` line is written when serv answers; every other format is written when the response ends, because the status, size and time are only known then (see [logging](logging.md)). The prefix step comes before auth, so a request outside the prefix gets its 404 without being asked for credentials. The auth step is a gate, and sets who is asking (`Caller`). `/__serv/health` passes without credentials, by exact path. With no user defined everyone is anonymous. With `--auth-header`, the gate looks at that header first: a request that carries it from a peer outside `--trusted-proxy` is a 403 (`layers/auth_header.rs` reads the header, `trusted_proxy.rs` judges the peer). `Caller` is then `Anonymous`, `User` (signed in by password) or `Proxied` (named by the trusted proxy's header); rules treat the two named ones alike, and only `User` opens the raw `PUT` door and the WebDAV write verbs. For requests carrying `Authorization`, the gate checks its per-connection-address sign-in throttle before verifying credentials, including for WebDAV and the sign-in URL. A locked-out address gets a JSON 429 with `Retry-After`. A valid login clears the address's failure history and makes the caller that user. An invalid login returns 401 and records a failure. With no `Authorization` header, a trusted header that names a declared user makes the caller that user, and one that names anybody else is a 403. The gate removes every `Access-Control-*` header from the response to a `Proxied` caller. A request that nobody is named in passes as anonymous only when some rule grants `anyone` something, else it is a 401. Each route then checks the path itself (step 4). Under `/dav` with `--webdav` and a user with a password defined, a request with no `Authorization` is always challenged, before any of this. `--header` adds one more layer outside all the others, so the 401 and the prefix 404 and 301 get the headers too.
2. **Path prefix.** With `--path-prefix`, `prefix::mount` is the only place that strips it. It rewrites the request's path and query, so everything after it, including auth, CORS and the handlers, sees paths without the prefix. A request outside the prefix gets a 404 (a 301 for the bare prefix). `--random-route` is the same mechanism: `run` adds one random segment to the prefix before the banner is printed (`PathPrefix::with_random_segment`, 16 bytes from the OS), and `strip` compares in constant time because the prefix can hold that secret. Without either flag, the router is used as is.
3. **Routing.** Paths under `/__serv/` go to internal routes: the JSON API, thumbnails, zip entries, folder downloads, live reload and the UI's own assets. With `--webdav`, paths under `/dav/` go to the WebDAV handler. Every other path is a file request, except a `PUT` on one when the raw `PUT` door is on (a user with a password is defined, some rule grants `upload`, no `-P`, and the root is a folder): that is an upload, handled by `api::fs::put`, which runs the same code as `fs/upload` and answers 201 or 204. The same door takes a `PATCH` on a file path (`api::fs::resume::raw_patch`, a resumable upload) and a `HEAD` with a bare `?upload` key (`raw_head`, the offset of one). Everywhere else a `PUT` or `PATCH` is the usual 405. `files::handle` makes this choice before any read, so with the door on, `HEAD /<path>?upload` is never the file's own `HEAD`. Under `/dav`, `PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`, `LOCK`, `UNLOCK` and `PROPPATCH` are handled by `dav::*` for a caller signed in by password who holds a write permission, and are a 405 for everyone else, as on a read-only mount. `dav` has the path to itself, so the raw `PUT` door never sees a `/dav` path.
4. **Path safety.** Every path from a URL, query string or request body goes through `safe_path`. It decodes the path once, rejects anything that escapes the root, and handles symlinks according to your flags. Dotfiles (with `--no-dotfiles`) and names matching `--hide` are refused there too. `safe_path` only confines a path to the root. It doesn't say who may read it: every read route then goes through `api::authz`, which checks `read` for the caller on the path as asked (before touching the disk) and again at the real location, so a link from a public folder into a private one doesn't open it. A refusal is a 401 for an anonymous caller when users exist, else a 403, and a missing path below a folder the caller can't read is refused rather than 404. A file opened in place of the one asked (`index.html`, the `-e` file, a `.br` or `.gz` sibling, the `--spa` file, `404.html`, a subtitle sidecar) gets its own check and is treated as missing when refused. The listing, search, size, folder download, WebDAV depth-1 and live reload filters use the same rules (`access::filter`) at the real location. The root is usually a folder, but it can be one file (`Root.file` holds the served name). Then `safe_path` accepts only `/` and `/<name>` and returns not found for every other path before touching the filesystem, so this one choke point confines every route to that file. The name filter is not applied to that name, because startup refuses a file that `--no-dotfiles` or `--hide` would hide. On Unix a write goes one step further than the name check. `write::folder` opens the checked, canonical folder from `/` one component at a time without following a symlink, and the write changes entries only through that handle (`openat`, `mkdirat`, `renameat`, `unlinkat`). A folder swapped for a link, or replaced by something that isn't a folder, after the check then fails with `409 Conflict` (`the folder changed during the request`) instead of redirecting the write. A folder moved away before the walk reaches it is a `404`. On Unix targets with neither `O_PATH` nor `O_SEARCH` (OpenBSD, DragonFly), the handles are opened for reading, so a write needs read permission on every folder above the served root as well; serv has no path-based fallback. On Windows and other non-Unix platforms the folder is its canonical path and the checks stay name-based. Each request also checks that the file's path still canonicalizes to itself, so a symlink swapped in after startup is not found rather than followed. Code that walks the root, such as search or folder downloads, walks a file and fails instead of listing the folder around it.
5. **Response.** A file is streamed with Range, ETag and compression support, except that `?hash` answers with the file's SHA-256 instead of its bytes. A folder serves its `index.html` if it has one. Otherwise, and for any `?view` URL, serv returns the embedded UI shell. `?raw` and `?simple` on a folder return a listing rendered on the server (`files/plain.rs`) from the same `Listing` the JSON API returns.
6. **Client side.** The UI reads the URL, then calls the JSON API for listings, search results, metadata and thumbnails. Navigation after that happens in the browser.

The prefix rule: paths stay root-relative, and a URL the server writes goes through `PathPrefix::join` or `PathPrefix::url`. That covers headers, HTML, XML, URL fields in JSON and the banner.

**Raw file safety.** Requests with `Service-Worker: script` receive a JSON 403 when they would serve a local file, including through WebDAV, `--spa` or `404.html`. Regular file responses vary on `Service-Worker` so a cache keeps ordinary reads separate from service-worker script fetches.

**How the UI learns the prefix.** One binary serves any prefix, so nothing is fixed at build time. The bundle is built with a relative Vite base. When `ui.rs` sends the shell, it turns the `./` asset references into `{prefix}/__serv/assets/…` and adds `<meta name="serv-path-prefix" content="/files">` to `<head>`. (An inline script would be refused by the shell's CSP.) `web/src/app/prefix.ts` reads the tag once, and a missing or malformed one means no prefix. The router strips the prefix from `location.pathname` once, and every URL helper adds it back.

The same way, the shell carries `<meta name="serv-single-file" content="1" />` only when serving one file. `web/src/app/single.ts` reads it once, so the UI starts as a viewer, without a flash of browser chrome or a `list` request. It gets the file's size and modification time from `info.file`. A route that isn't that file's viewer, such as a Markdown link to `docs/` or another file, shows a "serv is sharing only <name>" page with a link back, and hides the share and download buttons.

**The shell's CSP.** Each shell response gets a fresh 128-bit nonce. `ui.rs` writes `nonce="…"` into every `<script>` of the page and sends `script-src 'nonce-…' 'strict-dynamic' 'wasm-unsafe-eval'`. Only the shell's own scripts run, plus what they load: lazy chunks, the pdf.js worker, Mermaid and the Shiki highlighter's WebAssembly. A file served from the same origin can't be run by markup that lacks the nonce. Because the nonce changes on every response, the shell is sent `no-cache` with no ETag, so a 304 never hands back a page whose nonce doesn't match the new header. The policy also has `base-uri 'none'`, `form-action 'self'` and `frame-ancestors 'self'`. The shell is sent with `Referrer-Policy: same-origin`, so a `--random-route` secret in the page's URL never reaches another site in a `Referer` header.

With `--title`, `ui.rs` writes the text into the shell's `<title>`, and the header reads `info.title`, falling back to the page's `<title>` until info loads, so there is no flash.

The default sort travels the same way. With `--sort` or `--order`, `ui.rs` adds `<meta name="serv-sort" content="date desc" />` (the resolved key and order) unless it is `name asc`. `web/src/browser/order.ts` reads it when it creates the sort state, so the first listing is already in order and doesn't jump when `info` arrives. A sort saved in the visitor's `localStorage` (`serv:sort`) wins over the tag; the tag only replaces the built-in default when nothing valid is saved.

The heavier features keep work off the request path:

- **Search** builds a recursive index the first time you search, scores matches with `nucleo-matcher` on a blocking thread, and rebuilds in the background when the index goes stale. The index keeps each entry's size and modified time, read once per build, so size and date filters need no disk access at query time.
- **Thumbnails** are cached on disk, keyed by a hash of the file's path, size, modification time and the requested size. Image decodes and ffmpeg runs are limited by semaphores, so a big folder can't overload the machine.
- **Zip browsing** reads an archive's central directory once and keeps it in a small LRU cache. Entries stream straight out of the archive, with nothing extracted to disk.
- **Folder downloads** stream a zip, tar or tar.gz as it's built, without a temp file.
- **Per-folder bound.** Listings, Depth-1 `PROPFIND` and folder downloads read a folder's children through `dir_limit`, which fails once a folder yields more than 100,000 entries. Listings and `PROPFIND` answer 507 `too_many_entries`, and a download answers it up front for the chosen folder or fails the stream for one deeper down, so no request holds an unbounded number of names in memory.
- **Resumable uploads** (`PATCH`, `HEAD` and `DELETE` on `fs/upload`, and `PATCH` and `HEAD ?upload` on a file path) keep what has arrived in a partial file, `<target folder>/.serv-upload-<32 hex>.part`, next to where the file will land, so completion is one atomic move on the same filesystem. The name is a SHA-256 of the caller, the file name and the optional `Upload-Token`, so each caller's upload of one name is its own file and a restart finds it again. `write::partial` is the store: a registry (`Partials` in `AppState`) with one slot per known partial, whose lock covers the whole compare-and-append (the offset must equal the bytes held) so a handler that outlives its dead connection can never write at a wrong offset. A finished upload goes through the same `write::prepare_upload` and `write::finish_upload` as a one-shot one, so permissions, `onConflict`, preconditions and `--upload-mode` have a single copy. `api::fs::resume` holds the handlers for both doors. The registry also remembers for ten minutes (at most 1024) the answer of a finished upload that sent a token, so a lost answer can be replayed. The `.part` names are reserved in `NameFilter`, the one place every listing, search, size, archive, WebDAV and live reload filter goes through, so a partial is never listed, served, counted or archived. A background sweeper, spawned when some rule grants `upload` and the root is a folder, walks the root once at start (links not followed, at most 1,000,000 entries) to register the partials a stopped serv left, then removes the registered ones that are older than `--upload-expiry` on a tick of a quarter of it (250 ms to 60 s). It never walks the tree again.
- **WebDAV writes** reuse `write` and never place a byte themselves. `PUT` is `write::prepare_dav_put` (the upload code, falling back to `prepare_edit` for a caller who holds only `edit`) and `finish_upload`; `MKCOL` and `DELETE` are `write::mkdir` and `write::delete`; `MOVE` is `write::mv::move_to`, which `fs/move` wraps with its keep-the-name, never-replace rules; `COPY` (`dav/copy.rs`) walks the tree and calls `prepare_upload` and `finish_upload` per file through a `.serv-upload-*.part` file, and `mkdir` per folder. On Unix it opens each source folder through a handle and each source file in it without following a link, so a source swapped for a link while the copy runs is a failed entry, never read. So permissions, the folder rules, `--upload-mode`, `--max-upload`, hidden and reserved names and atomic placement have one copy. `dav/door.rs` holds what the verbs share: who may write, the guards, `Destination`, `Depth` and `Overwrite`, and the mapping of `write` errors to statuses. Locks are a table in `AppState` (`dav/locks.rs`): exclusive write locks keyed by the path as asked, at most 4096, with timeouts of at most an hour, dropped lazily when the table is touched and lost on restart. A tagged or untagged `If` header (`dav/ifheader.rs`) is evaluated by `door::lock_gate`, which every write verb runs after its guards and before it reads a body. `PROPPATCH` and `LOCK` return 413 for bodies over 64 KiB and 400 for body read errors. Only `/dav/` verbs look at it: the `fs/*` routes and the raw `PUT` door ignore locks. `OPTIONS` is decided from the rule table alone, per caller and path.
- **Trash** (`--trash`, Unix only). `write::delete` runs the same checks and then, in `write::trash`, makes `.serv-trash/<UTC time>-<16 hex>/`, recreates the entry's parent folders inside it and moves the entry there with one rename between two folder handles that never replaces anything, with no fallback to a copy or a permanent delete. A folder holding a folder on another device than the trash folder's is refused before the move; files aren't compared, because on an overlayfs a file can report another device than its folder. A purge task, spawned when `--trash` is on and the root is a folder, removes item folders whose name is older than `--trash-expiry`, at startup and then on a tick of a quarter of it (250 ms to 60 s), through the same handle-based remover as recursive delete, which here also never leaves the trash folder's device: an item holding a mount is kept whole. The purge takes the move gate once after listing the trash, to let a delete in flight finish, and removes without it, so a big item stalls no write; an item it can't remove is warned about once. The name `.serv-trash` is always reserved in `NameFilter`, and an existing trash folder is also reserved by its real path, so a symlink into it is hidden too.
- **Hashes** (`?hash`) are computed on a blocking thread that reads the file through one fixed 1 MiB buffer, so a large file never sits in memory. At most two files are hashed at once. Digests are cached in memory, keyed by path, size and modification time. A request whose client disconnects stops reading between chunks.
- **Live reload** uses a file watcher feeding a debounce thread, which broadcasts one event per batch of changes over Server-Sent Events. The batch carries every path, and each subscriber is sent only the changes under folders it can read. For a single file the watcher is on its folder, and events for any other path are dropped before the debounce, so a busy sibling never delays a reload.

## Connection limits

Plain TCP, TLS and Unix listeners share a cap of 4,096 accepted connections, including connections still negotiating TLS. At capacity, serv pauses accepting so pending connections wait in the operating system's listener backlog.

A TLS handshake has a 30-second deadline, and so do the headers of every HTTP request, on HTTP/1 and HTTP/2. The headers' clock starts at a different point in each case:

| Case | Clock starts | Clock stops |
|---|---|---|
| First request on a connection (both protocols) | when the connection is accepted (after TLS) | when the request reaches the router |
| HTTP/1, next request already buffered (pipelining) | when the previous exchange finishes | head parsed |
| HTTP/1, next request not yet arrived | when a socket read delivers its first bytes | head parsed |
| HTTP/2, every header block (request headers and trailers) | when serv reads the first byte of the HEADERS frame | when serv has read the last byte of the frame that carries `END_HEADERS`; CONTINUATION frames do not move the clock |

The first-request deadline is a hard cap from the start of the connection, and it includes the HTTP/2 preface. On expiry the connection is closed and nothing is written, with no 408 on HTTP/1 and no GOAWAY on HTTP/2. On HTTP/2 that ends every stream on the connection, since a half-sent header block blocks all other inbound frames.

serv picks the protocol itself: HTTP/2 is chosen when the first 24 bytes of the connection are the HTTP/2 preface (a preface split across TCP segments is waited for), and anything else is HTTP/1. Leading blank lines before the preface are not accepted. Hyper's HTTP/1 and HTTP/2 connection builders are used directly.

A persistent connection can wait 60 seconds between requests. The idle clock starts after the handler and its streaming bodies finish, or after the last active stream finishes for HTTP/2. A request is counted as active from the moment Hyper calls the service on the connection task, before its handler is first polled, so a request that arrives just as the idle deadline passes is not dropped. On HTTP/2 the idle clock also restarts when a header block that spanned several reads completes. An idle deadline that passes while a header read is in progress does not close the connection; the header deadline decides. Active uploads, downloads and live-reload streams can run across these deadlines.

The header deadline has limits:

- **HTTP/1 pipelining behind a running exchange.** Hyper does not read the next request until the current exchange ends, so a partial head sent behind a long download or upload is not on the clock until that exchange finishes. It then gets the full 30 seconds.
- **HTTP/1 detection of buffered requests** relies on how Hyper reads (only when its buffer is empty, outside head parsing), not on a documented API. Tests pin it, and it needs a re-check when Hyper is upgraded.
- **The clock counts from when serv reads the bytes**, not from when the kernel receives them.
- **Only header blocks are covered.** A stall inside an HTTP/2 DATA, PING or SETTINGS payload, or inside an HTTP/1 body, is governed by the body idle (60 seconds) and idle timeouts.
- **A client that stops draining its responses.** While serv cannot write to an HTTP/2 connection, h2 stops reading from it, so a header block that straddles a read boundary keeps its clock running without serv being able to read the rest. A client that stopped reading a large download and then sent a split header block can lose the connection after 30 seconds.
- **A client that stalls inside the 9-byte HTTP/2 frame header** counts as a header block starting, and is closed after 30 seconds.

## Project layout

```text
src/
  main.rs, lib.rs   entry point and app assembly
  cli.rs, config.rs CLI flags, their env vars and validated config
  config_file.rs    the TOML config file: a key per flag, [[user]] and [[access]]
  generate.rs       `--completions` and `--manpage`: shell completion scripts and the man page
  api/              /__serv/ route table and JSON handlers, the read check (authz.rs), the sign-in URL (login.rs) and the resumable upload handlers (fs/resume.rs)
  files/            raw file responses: Range, ETag, MIME, precompressed siblings, plain listings
  access/           users, the caller of a request, the folder rules (flags and `[[access]]`), the read filter, and the operations a caller may do in each folder
  dir_limit.rs      the shared bound on children read from one folder
  trusted_proxy.rs  the `--trusted-proxy` entries, and where a request came from
  prefix.rs         path prefix: parsing, stripping, URL building, mounting, and the random route segment
  safe_path.rs      path decoding and root containment
  names.rs          the name filter: `--no-dotfiles` and `--hide` patterns, and the reserved `.serv-upload-*.part` and `.serv-trash` names
  fallback.rs       SPA, proxy and 404 handling
  layers/           middleware: log (`log.rs`: formats, variables, the log file), the auth gate, its sign-in throttle (`throttle.rs`) and the `--auth-header` header (`auth_header.rs`), CORS, compression, robots, custom headers
  search/           fuzzy search index and folder sizes
  thumbs/           thumbnail generation and disk cache
  dav/              WebDAV: OPTIONS, PROPFIND, GET and the write verbs, with the lock table and the `If` header; one file per verb, `door.rs` for what they share
  archive/          zip browsing and streamed folder downloads
  media/            EXIF, video probing and subtitles
  write/            upload (also for a raw PUT), the partial store for resumable uploads (`partial.rs`) and its sweeper, edit (`fs/edit`: a UTF-8 text file of at most 1 MiB, keeping the replaced file's mode), preconditions, mkdir, rename, move and delete, and the trash (`trash.rs`); `folder/` holds the folder handle every write acts through (descriptors on Unix, a path elsewhere)
  livereload/       file watcher, SSE and HTML injection
  ui.rs             embedded web UI assets
web/src/
  app/              routing, theme and the path prefix
  browser/          folder browser: list, grid, sorting, selection
  search/           search palette
  viewer/           shared viewer chrome and prev/next navigation
  viewers/          one folder per viewer: image, video, pdf, markdown... `edit/` is the shared text editor the code, text and Markdown viewers open; for code it re-highlights in chunks through `lib/highlight`
  write/            uploads, pastes, new files, dialogs and the upload queue; `upload-store.ts` remembers the tokens of unfinished uploads in `localStorage`, so a reload can continue them
tests/              Rust integration tests, one file per area
docs/               User guides, API reference, design docs and README images
```
