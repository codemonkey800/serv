# How serv works

This is an overview for contributors. For usage, see the [README](../README.md). For the JSON API, see [`api.md`](api.md).

serv is a Rust server built on [axum](https://github.com/tokio-rs/axum) and [tower-http](https://github.com/tower-rs/tower-http), with a [SolidJS](https://www.solidjs.com/) web UI. At build time, `build.rs` runs Vite on `web/` and embeds the output in the binary with [rust-embed](https://github.com/pyrossh/rust-embed). At runtime, everything comes from one process with no files on disk besides the ones you serve and an optional thumbnail cache.

```mermaid
flowchart LR
  client["Browser or curl"] --> layers["Middleware<br/>log, auth, CORS, compression"]
  layers --> router{"Path starts<br/>with /__serv/?"}
  router -->|"yes"| api["JSON API, thumbnails,<br/>zip, live reload, writes"]
  router -->|"/dav/ with --webdav"| dav["Read-only WebDAV<br/>OPTIONS, PROPFIND, GET"]
  dav --> safe
  router -->|"no"| safe["safe_path<br/>resolve inside root"]
  safe --> found{"What is it?"}
  found -->|"file"| raw["Raw bytes<br/>Range, ETag, compression"]
  found -->|"file + ?view"| shell["Embedded web UI"]
  found -->|"folder"| index["index.html,<br/>else embedded web UI"]
  found -->|"nothing"| fallback["--spa, then -P proxy,<br/>then 404.html, then 404"]
  shell -.->|"fetches"| api
  index -.->|"fetches"| api
```

A request goes through these steps:

1. **Middleware.** The request log, basic auth, CORS and compression wrap the router, in that order.
2. **Routing.** Paths under `/__serv/` go to internal routes: the JSON API, thumbnails, zip entries, folder downloads, live reload and the UI's own assets. With `--webdav`, paths under `/dav/` go to the WebDAV handler. Every other path is a file request.
3. **Path safety.** Every path from a URL, query string or request body goes through `safe_path`. It decodes the path once, rejects anything that escapes the root, and handles symlinks and dotfiles according to your flags.
4. **Response.** A file is streamed with Range, ETag and compression support, except that `?hash` answers with the file's SHA-256 instead of its bytes. A folder serves its `index.html` if it has one. Otherwise, and for any `?view` URL, serv returns the embedded UI shell.
5. **Client side.** The UI reads the URL, then calls the JSON API for listings, search results, metadata and thumbnails. Navigation after that happens in the browser.

The heavier features keep work off the request path:

- **Search** builds a recursive index the first time you search, scores matches with `nucleo-matcher` on a blocking thread, and rebuilds in the background when the index goes stale.
- **Thumbnails** are cached on disk, keyed by a hash of the file's path, size, modification time and the requested size. Image decodes and ffmpeg runs are limited by semaphores, so a big folder can't overload the machine.
- **Zip browsing** reads an archive's central directory once and keeps it in a small LRU cache. Entries stream straight out of the archive, with nothing extracted to disk.
- **Folder downloads** stream a zip, tar or tar.gz as it's built, without a temp file.
- **Hashes** (`?hash`) are computed on a blocking thread that reads the file through one fixed 1 MiB buffer, so a large file never sits in memory. At most two files are hashed at once. Digests are cached in memory, keyed by path, size and modification time. A request whose client disconnects stops reading between chunks.
- **Live reload** uses a file watcher feeding a debounce thread, which broadcasts one event per batch of changes over Server-Sent Events.

## Project layout

```text
src/
  main.rs, lib.rs   entry point and app assembly
  cli.rs, config.rs CLI flags, their env vars and validated config
  api/              /__serv/ route table and JSON handlers
  files/            raw file responses: Range, ETag, MIME, precompressed siblings
  access/           users and the caller of a request
  safe_path.rs      path decoding and root containment
  fallback.rs       SPA, proxy and 404 handling
  layers/           middleware: log, auth, CORS, compression, robots
  search/           fuzzy search index and folder sizes
  thumbs/           thumbnail generation and disk cache
  dav/              read-only WebDAV: OPTIONS, PROPFIND, GET
  archive/          zip browsing and streamed folder downloads
  media/            EXIF, video probing and subtitles
  write/            upload, mkdir, rename and delete
  livereload/       file watcher, SSE and HTML injection
  ui.rs             embedded web UI assets
web/src/
  app/              routing and theme
  browser/          folder browser: list, grid, sorting, selection
  search/           search palette
  viewer/           shared viewer chrome and prev/next navigation
  viewers/          one folder per viewer: image, video, pdf, markdown...
  write/            uploads, dialogs and the upload queue
tests/              Rust integration tests, one file per area
docs/               API reference, design mockups and README images
```
