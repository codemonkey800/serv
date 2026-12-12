# How serv works

This is an overview for contributors. For usage, see the [README](../README.md). For the JSON API, see [`api.md`](api.md).

serv is a Rust server built on [axum](https://github.com/tokio-rs/axum) and [tower-http](https://github.com/tower-rs/tower-http), with a [SolidJS](https://www.solidjs.com/) web UI. At build time, `build.rs` runs Vite on `web/` and embeds the output in the binary with [rust-embed](https://github.com/pyrossh/rust-embed). At runtime, everything comes from one process with no files on disk besides the ones you serve and an optional thumbnail cache.

```mermaid
flowchart LR
  client["Browser or curl"] --> log["Request log"]
  log --> prefix{"Inside the<br/>path prefix?"}
  prefix -->|"no"| outside["404, or 301 for<br/>the bare prefix"]
  prefix -->|"yes, prefix stripped"| layers["Middleware<br/>gate, CORS, compression"]
  layers --> router{"Path starts<br/>with /__serv/?"}
  router -->|"yes"| api["JSON API, thumbnails,<br/>zip, live reload, writes"]
  router -->|"/dav/ with --webdav"| dav["Read-only WebDAV<br/>OPTIONS, PROPFIND, GET"]
  dav --> safe
  router -->|"PUT on a file path,<br/>door on"| write["Write code<br/>upload, 201 or 204"]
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

1. **Middleware.** The request log, the path prefix, basic auth, CORS and compression wrap the router, in that order. The log sees the path as received, but writes the `--random-route` secret as `***` in every format. The `default` line is written when serv answers; every other format is written when the response ends, because the status, size and time are only known then (see [logging](logging.md)). The prefix step comes before auth, so a request outside the prefix gets its 404 without being asked for credentials. The auth step is a gate, and sets who is asking (`Caller`). `/__serv/health` passes without credentials, by exact path. With no user defined everyone is anonymous. A valid `Authorization` makes the caller that user, and an invalid one is a 401 with the challenge, never anonymous access. With no `Authorization` header, a request passes as anonymous only when some rule grants `anyone` something, else it is a 401. Each route then checks the path itself (step 4). Under `/dav` with `--webdav` and a user defined, an anonymous request is always challenged. `--header` adds one more layer outside all the others, so the 401 and the prefix 404 and 301 get the headers too.
2. **Path prefix.** With `--path-prefix`, `prefix::mount` is the only place that strips it. It rewrites the request's path and query, so everything after it, including auth, CORS and the handlers, sees paths without the prefix. A request outside the prefix gets a 404 (a 301 for the bare prefix). `--random-route` is the same mechanism: `run` adds one random segment to the prefix before the banner is printed (`PathPrefix::with_random_segment`, 16 bytes from the OS), and `strip` compares in constant time because the prefix can hold that secret. Without either flag, the router is used as is.
3. **Routing.** Paths under `/__serv/` go to internal routes: the JSON API, thumbnails, zip entries, folder downloads, live reload and the UI's own assets. With `--webdav`, paths under `/dav/` go to the WebDAV handler. Every other path is a file request, except a `PUT` on one when the raw `PUT` door is on (a user is defined, some rule grants `upload`, no `-P`, and the root is a folder): that is an upload, handled by `api::fs::put`, which runs the same code as `fs/upload` and answers 201 or 204. Everywhere else a `PUT` is the usual 405. `/dav` stays read-only.
4. **Path safety.** Every path from a URL, query string or request body goes through `safe_path`. It decodes the path once, rejects anything that escapes the root, and handles symlinks according to your flags. Dotfiles (with `--no-dotfiles`) and names matching `--hide` are refused there too. `safe_path` only confines a path to the root. It doesn't say who may read it: every read route then goes through `api::authz`, which checks `read` for the caller on the path as asked (before touching the disk) and again at the real location, so a link from a public folder into a private one doesn't open it. A refusal is a 401 for an anonymous caller when users exist, else a 403, and a missing path below a folder the caller can't read is refused rather than 404. A file opened in place of the one asked (`index.html`, the `-e` file, a `.br` or `.gz` sibling, the `--spa` file, `404.html`, a subtitle sidecar) gets its own check and is treated as missing when refused. The listing, search, size, folder download, WebDAV depth-1 and live reload filters use the same rules (`access::filter`) at the real location. The root is usually a folder, but it can be one file (`Root.file` holds the served name). Then `safe_path` accepts only `/` and `/<name>` and returns not found for every other path before touching the filesystem, so this one choke point confines every route to that file. The name filter is not applied to that name, because startup refuses a file that `--no-dotfiles` or `--hide` would hide. Each request also checks that the file's path still canonicalizes to itself, so a symlink swapped in after startup is not found rather than followed. Code that walks the root, such as search or folder downloads, walks a file and fails instead of listing the folder around it.
5. **Response.** A file is streamed with Range, ETag and compression support, except that `?hash` answers with the file's SHA-256 instead of its bytes. A folder serves its `index.html` if it has one. Otherwise, and for any `?view` URL, serv returns the embedded UI shell. `?raw` and `?simple` on a folder return a listing rendered on the server (`files/plain.rs`) from the same `Listing` the JSON API returns.
6. **Client side.** The UI reads the URL, then calls the JSON API for listings, search results, metadata and thumbnails. Navigation after that happens in the browser.

The prefix rule: paths stay root-relative, and a URL the server writes goes through `PathPrefix::join` or `PathPrefix::url`. That covers headers, HTML, XML, URL fields in JSON and the banner.

**How the UI learns the prefix.** One binary serves any prefix, so nothing is fixed at build time. The bundle is built with a relative Vite base. When `ui.rs` sends the shell, it turns the `./` asset references into `{prefix}/__serv/assets/…` and adds `<meta name="serv-path-prefix" content="/files">` to `<head>`. (An inline script would be refused by the shell's CSP.) `web/src/app/prefix.ts` reads the tag once, and a missing or malformed one means no prefix. The router strips the prefix from `location.pathname` once, and every URL helper adds it back.

The same way, the shell carries `<meta name="serv-single-file" content="1" />` only when serving one file. `web/src/app/single.ts` reads it once, so the UI starts as a viewer, without a flash of browser chrome or a `list` request. It gets the file's size and modification time from `info.file`. A route that isn't that file's viewer, such as a Markdown link to `docs/` or another file, shows a "serv is sharing only <name>" page with a link back, and hides the share and download buttons.

With `--title`, `ui.rs` writes the text into the shell's `<title>`, and the header reads `info.title`, falling back to the page's `<title>` until info loads, so there is no flash.

The default sort travels the same way. With `--sort` or `--order`, `ui.rs` adds `<meta name="serv-sort" content="date desc" />` (the resolved key and order) unless it is `name asc`. `web/src/browser/order.ts` reads it when it creates the sort state, so the first listing is already in order and doesn't jump when `info` arrives. A sort saved in the visitor's `localStorage` (`serv:sort`) wins over the tag; the tag only replaces the built-in default when nothing valid is saved.

The heavier features keep work off the request path:

- **Search** builds a recursive index the first time you search, scores matches with `nucleo-matcher` on a blocking thread, and rebuilds in the background when the index goes stale.
- **Thumbnails** are cached on disk, keyed by a hash of the file's path, size, modification time and the requested size. Image decodes and ffmpeg runs are limited by semaphores, so a big folder can't overload the machine.
- **Zip browsing** reads an archive's central directory once and keeps it in a small LRU cache. Entries stream straight out of the archive, with nothing extracted to disk.
- **Folder downloads** stream a zip, tar or tar.gz as it's built, without a temp file.
- **Hashes** (`?hash`) are computed on a blocking thread that reads the file through one fixed 1 MiB buffer, so a large file never sits in memory. At most two files are hashed at once. Digests are cached in memory, keyed by path, size and modification time. A request whose client disconnects stops reading between chunks.
- **Live reload** uses a file watcher feeding a debounce thread, which broadcasts one event per batch of changes over Server-Sent Events. The batch carries every path, and each subscriber is sent only the changes under folders it can read. For a single file the watcher is on its folder, and events for any other path are dropped before the debounce, so a busy sibling never delays a reload.

## Project layout

```text
src/
  main.rs, lib.rs   entry point and app assembly
  cli.rs, config.rs CLI flags, their env vars and validated config
  config_file.rs    the TOML config file: a key per flag, [[user]] and [[access]]
  generate.rs       `--completions` and `--manpage`: shell completion scripts and the man page
  api/              /__serv/ route table and JSON handlers, the read check (authz.rs) and the sign-in URL (login.rs)
  files/            raw file responses: Range, ETag, MIME, precompressed siblings, plain listings
  access/           users, the caller of a request, the folder rules (flags and `[[access]]`), the read filter, and the operations a caller may do in each folder
  prefix.rs         path prefix: parsing, stripping, URL building, mounting, and the random route segment
  safe_path.rs      path decoding and root containment
  names.rs          the name filter: `--no-dotfiles` and `--hide` patterns
  fallback.rs       SPA, proxy and 404 handling
  layers/           middleware: log (`log.rs`: formats, variables, the log file), the auth gate, CORS, compression, robots, custom headers
  search/           fuzzy search index and folder sizes
  thumbs/           thumbnail generation and disk cache
  dav/              read-only WebDAV: OPTIONS, PROPFIND, GET
  archive/          zip browsing and streamed folder downloads
  media/            EXIF, video probing and subtitles
  write/            upload (also for a raw PUT), edit (`fs/edit`: a UTF-8 text file of at most 1 MiB, keeping the replaced file's mode), preconditions, mkdir, rename, move and delete
  livereload/       file watcher, SSE and HTML injection
  ui.rs             embedded web UI assets
web/src/
  app/              routing, theme and the path prefix
  browser/          folder browser: list, grid, sorting, selection
  search/           search palette
  viewer/           shared viewer chrome and prev/next navigation
  viewers/          one folder per viewer: image, video, pdf, markdown... `edit/` is the shared text editor the code, text and Markdown viewers open
  write/            uploads, pastes, new files, dialogs and the upload queue
tests/              Rust integration tests, one file per area
docs/               API reference, design mockups and README images
```
