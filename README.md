# serv

**A fast, single-binary static file server with a file browser and viewers built in.**

serv is a drop-in replacement for NPM's [`http-server`](https://github.com/http-party/http-server). It takes the same flags, so it works in existing scripts. Point it at a folder and you get a modern web UI for browsing, searching and previewing files. Every path still serves the raw file, exactly like http-server.

![serv's file browser in grid view, showing a folder of images](docs/images/browser-grid.jpg)

## Highlights

- **One binary, no runtime.** The web UI is compiled into the executable. There is nothing else to install or ship.
- **Works like http-server.** Same flag names, same raw-file URLs, plus SPA mode, a proxy fallback, HTTPS and basic auth.
- **A real file browser.** List and grid views, thumbnails, sorting, filters, and a virtualized list that stays smooth past 10,000 entries.
- **Viewers for most file types.** Images, video, audio, PDF, Markdown, code, CSV, JSON, fonts, zip archives and HTML all open in the browser.
- **Fuzzy search.** Press `/` to search the folder you're in, or everything under the root.
- **Write mode.** Turn on uploads, new folders, rename and delete with one flag, guarded by safety checks.
- **Live reload.** Pages reload when files change. CSS-only changes swap stylesheets in place.
- **Share with your phone.** The startup banner prints your LAN address and a QR code.
- **Light and dark themes.** It follows your system theme, or you can pick one.
- **Keyboard first.** Every main action has a shortcut.

## Install

The package is `serv-cli` and the command it installs is `serv`. Pick one channel.

**Homebrew** (macOS, Linux)

```sh
brew install codemonkey800/tap/serv-cli
```

**Shell installer** (macOS, Linux). It puts `serv` in `~/.local/bin`, so make sure that folder is on your `PATH`.

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/codemonkey800/serv/releases/latest/download/serv-cli-installer.sh | sh
```

**PowerShell installer** (Windows). It puts `serv.exe` in `.local\bin` under your home folder.

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/codemonkey800/serv/releases/latest/download/serv-cli-installer.ps1 | iex"
```

**Scoop** (Windows)

```powershell
scoop bucket add codemonkey800 https://github.com/codemonkey800/scoop-bucket
scoop install serv-cli
```

**winget** (Windows)

```powershell
winget install codemonkey800.serv-cli
```

This works once the first submission to `microsoft/winget-pkgs` is merged.

**Debian, Ubuntu.** Download the `.deb` for your CPU (`amd64` or `arm64`) from the [latest release](https://github.com/codemonkey800/serv/releases/latest), then install it:

```sh
sudo apt install ./serv-cli_<version>-1_amd64.deb
```

**Fedora, RHEL.** Install the `.rpm` (`x86_64` or `aarch64`) straight from the release. The packages aren't signed, so dnf needs `--nogpgcheck`.

```sh
sudo dnf install --nogpgcheck https://github.com/codemonkey800/serv/releases/download/v<version>/serv-cli-<version>-1.x86_64.rpm
```

**Arch Linux** (AUR). `serv-cli-bin` installs the prebuilt binary. `serv-cli` builds from source.

```sh
yay -S serv-cli-bin
```

**Nix**

```sh
nix-shell -p serv-cli
```

This works once the package is merged into nixpkgs.

**Cargo.** `cargo binstall` downloads the prebuilt binary. `cargo install` builds it, and needs only Rust, because the crate ships the compiled web UI.

```sh
cargo binstall serv-cli
cargo install serv-cli
```

**From source.** The build also compiles the web UI, so you need Rust 1.85 or newer, Node 24 and pnpm.

```sh
git clone https://github.com/codemonkey800/serv
cd serv
cargo install --path .
```

Or install straight from GitHub: `cargo install --git https://github.com/codemonkey800/serv`.

The Linux packages and archives are static builds for x86_64 and aarch64.

`ffmpeg` is optional. When it's on your `PATH`, serv adds video thumbnails and video metadata.

## Quick start

```sh
serv                              # serve ./public if it exists, else the current folder, on :8080
serv ~/Pictures                   # serve a folder
serv -p 0 .                       # pick any free port; the banner prints it
serv dist --spa                   # single-page app: unknown routes get index.html
serv --live-reload site           # reload open pages when files change
serv -a 127.0.0.1 --write ~/inbox # accept uploads, loopback only
```

<p align="center">
  <img src="docs/images/terminal.png" alt="serv's startup banner with local and network URLs and a QR code" width="560">
</p>

When you don't give a port, serv tries 8080 and then each port up to 8100. If you do give one and it's busy, serv exits with an error. The banner lists the local and network URLs, with a QR code for the first network URL so you can open it on your phone.

## Features

### File browser

Folders open in a browser with list and grid views. Grid view shows thumbnails for images, and for videos when ffmpeg is available. You can sort by name, size, date or kind, filter by kind, show hidden files, and download any folder as a zip. Rows are virtualized, so folders with tens of thousands of entries scroll smoothly.

![serv's file browser in list view with the dark theme](docs/images/browser-list-dark.png)

### Viewers

Add `?view` to any file URL, or click a file in the browser, to open it in a viewer. The left and right arrow keys move to the previous and next file in the folder.

| | |
| --- | --- |
| ![Image viewer showing EXIF details](docs/images/viewer-image.jpg) | ![Video player with subtitles](docs/images/viewer-video.jpg) |
| **Images.** Zoom, rotate, EXIF details and a slideshow. | **Video.** Subtitles from nearby `.vtt` and `.srt` files, playback speed, picture in picture and resume. |
| ![Markdown viewer rendering a Mermaid diagram](docs/images/viewer-markdown.png) | ![Code viewer with Rust syntax highlighting](docs/images/viewer-code.png) |
| **Markdown.** Sanitized rendering with Mermaid diagrams, footnotes and task lists. | **Code.** Syntax highlighting for dozens of languages, with line wrap and copy. |
| ![CSV viewer filtering 2,500 rows](docs/images/viewer-csv.png) | ![PDF viewer showing a report](docs/images/viewer-pdf.png) |
| **CSV and TSV.** A virtualized table with a filter box. | **PDF.** Rendered with pdf.js, with find, outline, zoom and a dark-mode invert. |
| ![JSON viewer showing a collapsible tree](docs/images/viewer-json.png) | ![Audio player with a playlist of the folder](docs/images/viewer-audio.png) |
| **JSON.** A collapsible tree with a raw view. | **Audio.** Plays the whole folder as a playlist. |

<details>
<summary><b>All supported formats</b></summary>

| Kind      | Formats | Notes |
| --------- | ------- | ----- |
| Image     | png, jpg, jpeg, gif, webp, avif, bmp, ico, svg, apng, tif, tiff, heic, heif | Zoom, rotate, EXIF info, slideshow. TIFF shows only in browsers that decode it, such as Safari |
| Video     | mp4, m4v, webm, mov, mkv, ogv, avi | Subtitles from same-folder `.vtt` and `.srt` files, speed, picture in picture, resume |
| Audio     | mp3, m4a, aac, ogg, oga, opus, wav, flac, weba | Plays the folder as a playlist |
| PDF       | pdf | pdf.js, with find, outline, zoom, passwords and a dark-mode invert |
| Markdown  | md, markdown, mdx | Rendered and sanitized, with Mermaid diagrams, footnotes and task lists |
| Code      | rs, ts, js, py, go, c, sh, toml, yaml, css, sql and many more, plus Dockerfile and Makefile | Syntax highlighting with Shiki |
| Text      | txt, log, srt, vtt, plus README, LICENSE and CHANGELOG | The code viewer, without highlighting |
| CSV       | csv, tsv | Virtualized table with a filter |
| JSON      | json, jsonc, geojson | Collapsible tree |
| Font      | ttf, otf, woff, woff2 | Sample text and glyphs |
| Archive   | zip, cbz, jar | Browse and open entries without extracting |
| HTML      | html, htm | Sandboxed preview |

Anything else gets a card with download and raw-file links.

**Browser codecs.** Video and images play in your browser, so your browser decides what it can decode. serv never transcodes. No browser decodes HEIC or HEIF reliably, so the image viewer shows a download card for them. HEVC (H.265) video plays only where the browser and OS support it, such as Safari. Elsewhere the viewer explains why and offers a download. The same applies to codecs inside `.mkv` and `.avi` files.

</details>

### Search

Press `/` or `Cmd+K` anywhere to open fuzzy search. Search the current folder or everything under the root. `Enter` opens the result, and `Cmd+Enter` shows it in its folder. The index is built on the server the first time you search, and it rebuilds in the background once it goes stale.

![Fuzzy search palette with matching files](docs/images/search.png)

### Write mode

`--write` turns the browser into a simple file manager. You can drag and drop files or pick them to upload, create folders, rename, and delete. Uploads show live progress, speed and time left, and you can cancel them.

![Upload queue showing four files in progress](docs/images/write-upload.png)

Write mode is built to be safe by default:

- **Root only.** Every write path is checked, so nothing lands outside the served folder. Writes never follow symlinks.
- **Atomic uploads.** Uploads stream to a temp file and move into place only when complete.
- **Cross-site protection.** Write requests need an `X-Serv-Write: 1` header, which a form or link on another site can't send. When the browser sends `Origin`, it must match the host.
- **DNS rebinding protection.** Without auth, writes only work through an IP address, `localhost` or `*.localhost`.
- **Auth on the network.** `--write` on a non-loopback address won't start without `--username` and `--password`. The default address is `0.0.0.0`, so either add auth or bind with `-a 127.0.0.1`. `--unsafe-open-write` skips this check. Use it only on a network you trust.
- **No silent overwrites.** Rename never replaces an existing name. Uploads ask before they overwrite.
- **Size limits.** `--max-upload` caps the size of each upload.

> [!WARNING]
> Delete is permanent. There is no trash and no undo. The browser asks before every delete, and deleting a folder removes everything in it.

### Live reload

`--live-reload` watches the served folder and tells open pages about changes over Server-Sent Events. serv adds a small script to every HTML page it serves. When only `.css` files change, stylesheets reload in place. Any other change reloads the page. Changes are batched for 100 ms, so a build that writes many files causes one reload.

### JSON API

The web UI talks to serv through a small JSON API under `/__serv/`. You can use it from scripts too. A folder URL requested with `Accept: application/json` also returns its listing. [`docs/api.md`](docs/api.md) documents every route, parameter, JSON shape and error code.

```sh
curl -H 'Accept: application/json' http://127.0.0.1:8080/
curl 'http://127.0.0.1:8080/__serv/api/search?q=invoice'
```

## Usage

### URLs

| URL                 | Response |
| ------------------- | -------- |
| `/a/photo.jpg`      | The raw file, with Range, ETag and compression |
| `/a/photo.jpg?view` | The viewer for that file |
| `/a/`               | `index.html` if present, else the browser |
| `/a/?browse`        | The browser, even when `index.html` exists |
| `/a/file?download`  | The file as an attachment |

When a path matches nothing, serv tries these in order: the `--spa` file, the `-P` proxy, a root `404.html`, and then its own 404 page.

### More examples

```sh
serv -a 127.0.0.1 -p 3000 dist                        # loopback only, port 3000
serv -P http://localhost:5000 .                       # proxy anything that isn't a file
serv --write --username me --password secret ~/share  # write mode on the LAN, with auth
serv -S -C cert.pem -K key.pem .                      # HTTPS
```

### Flags

<details>
<summary><b>Full flag reference</b></summary>

Flags marked **new** have no http-server equivalent. A flag with an optional value takes it only after `=`, as in `--spa=app.html`. That way `serv --spa dist` serves `dist`.

| serv flag                         | http-server               | What it does |
| --------------------------------- | ------------------------- | ------------ |
| `[path]`                          | `[path]`                  | Folder to serve. Default `./public` if it exists, else `.` |
| `-p`, `--port <PORT>`             | `-p`, `--port`            | Port. `0` picks a free one |
| `-a`, `--address <IP>`            | `-a`                      | Address to bind. Default `0.0.0.0` |
| `-d <BOOL>`                       | `-d`                      | Show folder listings. Default `true` |
| `-i <BOOL>`                       | `-i`                      | Serve `index.html` for folders. Default `true` |
| `-g`, `--gzip`                    | `-g`, `--gzip`            | Serve a `.gz` sibling when the client accepts gzip |
| `-b`, `--brotli`                  | `-b`, `--brotli`          | Serve a `.br` sibling when the client accepts brotli |
| `--no-compress`                   | **new**                   | Turn off on-the-fly brotli and gzip compression |
| `-e`, `--ext <EXT>`               | `-e`, `--ext`             | Extension tried for extension-less paths. Default `html` |
| `-s`, `--silent`                  | `-s`, `--silent`          | No request log and no banner |
| `--cors[=HEADERS]`                | `--cors`                  | Enable CORS, optionally with extra allowed headers |
| `-o[=PATH]`                       | `-o [path]`               | Open the browser after starting |
| `-c <SECS>`                       | `-c`                      | Cache-Control max-age. `-1` sends `no-store`. Unset sends `no-cache` with an ETag, where http-server defaults to 3600 |
| `-U`, `--utc`                     | `-U`, `--utc`             | Log dates in UTC |
| `--log-ip`                        | `--log-ip`                | Log the client IP address |
| `-P`, `--proxy <URL>`             | `-P`, `--proxy`           | Proxy requests that resolve to nothing |
| `--spa[=FILE]`                    | **new**                   | Serve this root file, default `index.html`, for unknown extension-less HTML requests |
| `--username <USER>`               | `--username`              | Basic auth user. Also `SERV_USERNAME` |
| `--password <PASS>`               | `--password`              | Basic auth password. Also `SERV_PASSWORD` |
| `-S`, `--tls`, `--ssl`            | `-S`, `--tls`, `--ssl`    | Serve HTTPS |
| `-C`, `--cert <FILE>`             | `-C`, `--cert`            | TLS certificate. Default `cert.pem` |
| `-K`, `--key <FILE>`              | `-K`, `--key`             | TLS private key. Default `key.pem` |
| `-r`, `--robots[=TXT]`            | `-r`, `--robots`          | Serve `/robots.txt`, optionally with custom content |
| `--no-dotfiles`                   | `--no-dotfiles`           | Hide and refuse dotfiles |
| `--mimetypes <FILE>`              | `--mimetypes`             | Extra MIME mappings in Apache `.types` format |
| `--live-reload`                   | **new**                   | Reload open pages when files change |
| `--write`                         | **new**                   | Write mode: upload, new folder, rename, delete |
| `--unsafe-open-write`             | **new**                   | Allow `--write` on a non-loopback address without auth |
| `--max-upload <SIZE>`             | **new**                   | Upload size limit, like `500M` or `2G`. Default unlimited |
| `--follow-external-symlinks`      | **new**                   | Serve symlinks that point outside the root |
| `--cache-dir <DIR>`               | **new**                   | Thumbnail cache. Default the OS cache folder plus `/serv`. Also `SERV_CACHE_DIR` |
| `--no-thumbs`                     | **new**                   | Turn off thumbnails |
| `--no-qr`                         | **new**                   | Don't print a QR code in the banner |
| `-v`, `--version`                 | `-v`, `--version`         | Print the version |
| `-h`, `--help`                    | `-h`, `--help`            | Print help |

http-server's `-t` timeout, `--proxy-options` and `--proxy-config` aren't supported.

</details>

### Keyboard shortcuts

<details>
<summary><b>All keyboard shortcuts</b></summary>

`mod` is Ctrl, or Cmd on a Mac. Shortcuts don't fire while you're typing in a field, except where noted.

**Browser**

| Key                    | Action |
| ---------------------- | ------ |
| `j` / `↓`, `k` / `↑`   | Next or previous row; in grid view, next or previous grid row |
| `←` / `→`              | Previous or next tile, in grid view |
| `g`, `Shift+G`         | First or last entry |
| `Enter`, `o`           | Open the selected entry |
| `Backspace`, `h`       | Go to the parent folder |
| `Shift+N`              | New folder, in write mode |
| `F2`                   | Rename the selected entry, in write mode |
| `Delete`, `mod+Backspace` | Delete the selected entry, in write mode |

**Search**

| Key                    | Action |
| ---------------------- | ------ |
| `/`, `mod+K`           | Open search. `mod+K` also works from a field |
| `↓` / `Ctrl+N`, `↑` / `Ctrl+P` | Next or previous result |
| `Enter`                | Open the result |
| `mod+Enter`            | Show the result in its folder |
| `Esc`                  | Close search |

**Every viewer**

| Key        | Action |
| ---------- | ------ |
| `←` / `→`  | Previous or next file in the folder |
| `Esc`      | Close the viewer, or the open menu or dialog first |

**Image**

| Key                | Action |
| ------------------ | ------ |
| `+` / `=`, `-`     | Zoom in, zoom out |
| `0`                | Fit to the window |
| `1`                | Actual size |
| `r`, `Shift+R`     | Rotate clockwise, counter-clockwise |
| `i`                | Show or hide the info panel |
| `Space`            | Pause or resume the slideshow, while one runs |
| `Esc`              | Stop the slideshow |

**Video**

| Key                       | Action |
| ------------------------- | ------ |
| `Space`                   | Play or pause |
| `Shift+←` / `Shift+→`     | Seek back or forward 5 seconds |
| `f`                       | Fullscreen |
| `m`                       | Mute |

**Audio**: `Space` plays or pauses.

**PDF**

| Key                   | Action |
| --------------------- | ------ |
| `PageUp` / `PageDown` | Previous or next page |
| `+` / `=`, `-`        | Zoom in, zoom out. `mod`+wheel zooms around the cursor |
| `0`                   | Fit width |
| `mod+F`               | Find. Works from a field |
| `Enter`, `Shift+Enter`| Next or previous match, in the find box |

**CSV**: `Esc` in the filter box clears it.

</details>

## How it works

serv is a Rust server built on [axum](https://github.com/tokio-rs/axum) and [tower-http](https://github.com/tower-rs/tower-http), with a [SolidJS](https://www.solidjs.com/) web UI. At build time, `build.rs` runs Vite on `web/` and embeds the output in the binary with [rust-embed](https://github.com/pyrossh/rust-embed). At runtime, everything comes from one process with no files on disk besides the ones you serve and an optional thumbnail cache.

```mermaid
flowchart LR
  client["Browser or curl"] --> layers["Middleware<br/>log, auth, CORS, compression"]
  layers --> router{"Path starts<br/>with /__serv/?"}
  router -->|"yes"| api["JSON API, thumbnails,<br/>zip, live reload, writes"]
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
2. **Routing.** Paths under `/__serv/` go to internal routes: the JSON API, thumbnails, zip entries, folder downloads, live reload and the UI's own assets. Every other path is a file request.
3. **Path safety.** Every path from a URL, query string or request body goes through `safe_path`. It decodes the path once, rejects anything that escapes the root, and handles symlinks and dotfiles according to your flags.
4. **Response.** A file is streamed with Range, ETag and compression support. A folder serves its `index.html` if it has one. Otherwise, and for any `?view` URL, serv returns the embedded UI shell.
5. **Client side.** The UI reads the URL, then calls the JSON API for listings, search results, metadata and thumbnails. Navigation after that happens in the browser.

The heavier features keep work off the request path:

- **Search** builds a recursive index the first time you search, scores matches with `nucleo-matcher` on a blocking thread, and rebuilds in the background when the index goes stale.
- **Thumbnails** are cached on disk, keyed by a hash of the file's path, size, modification time and the requested size. Image decodes and ffmpeg runs are limited by semaphores, so a big folder can't overload the machine.
- **Zip browsing** reads an archive's central directory once and keeps it in a small LRU cache. Entries stream straight out of the archive, with nothing extracted to disk.
- **Folder downloads** stream a zip as it's built, without a temp file.
- **Live reload** uses a file watcher feeding a debounce thread, which broadcasts one event per batch of changes over Server-Sent Events.

### Project layout

```text
src/
  main.rs, lib.rs   entry point and app assembly
  cli.rs, config.rs http-server compatible flags and validated config
  api/              /__serv/ route table and JSON handlers
  files/            raw file responses: Range, ETag, MIME, precompressed siblings
  safe_path.rs      path decoding and root containment
  fallback.rs       SPA, proxy and 404 handling
  layers/           middleware: log, auth, CORS, compression, robots
  search/           fuzzy search index and folder sizes
  thumbs/           thumbnail generation and disk cache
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

## Development

### Prerequisites

- Rust 1.85 or newer
- Node 24
- pnpm

### Build and run

`build.rs` runs `pnpm install --frozen-lockfile` and the Vite build in `web/`, then embeds `web/dist` into the binary. If pnpm isn't on your `PATH`, the build stops with an error that says so.

```sh
cargo build --release
./target/release/serv ~/some/folder
```

### Working on the server only

Set `SERV_SKIP_WEB_BUILD=1` to skip the Vite build. The binary then embeds a placeholder page instead of the UI. That's fine for working on the server and its tests, and it makes builds much faster.

```sh
SERV_SKIP_WEB_BUILD=1 cargo test
```

To embed a UI you already built, run `pnpm --dir web install --frozen-lockfile && pnpm --dir web run build` and then set `SERV_WEB_PREBUILT=1`. `build.rs` uses `web/dist` as it is and doesn't call pnpm. CI and the release builds work this way.

### Working on the web UI

Run serv, then start Vite's dev server against it. Vite proxies every `/__serv/` request, except the UI's own assets, to `SERV_URL`. It defaults to `http://127.0.0.1:8080`.

```sh
cargo run -- -p 8080 ~/some/folder
pnpm --dir web dev

# or point it at another serv
SERV_URL=http://127.0.0.1:9000 pnpm --dir web dev
```

The proxy rewrites `Host` but keeps the browser's `Origin`, so write routes refuse requests from the dev server. Test write mode against serv's own port.

### Checks

Run these before you open a pull request. CI runs the same checks on every pull request and push to `main`, on Linux, macOS and Windows.

```sh
cargo fmt --check
cargo clippy --all-targets
cargo test
pnpm --dir web test
pnpm --dir web typecheck
```

CI also builds the crates.io package with `packaging/crate.sh check`. [`docs/releasing.md`](docs/releasing.md) covers releases.

There is also a small load generator for quick performance checks:

```sh
cargo run --release --example bench -- -c 16 -d 5 http://127.0.0.1:8080/some/file
```

## Contributing

Contributions are welcome, from bug reports to new viewers.

- **Report bugs** by [opening an issue](https://github.com/codemonkey800/serv/issues). Include your OS, browser, the serv command you ran, and the steps to reproduce.
- **Suggest features** in an issue before you start on anything large, so we can agree on the approach first.
- **Send pull requests** against `main`. Keep each one focused on a single change.

When you make a change:

1. Fork the repo and create a branch with a descriptive name, like `fix/range-header` or `feat/epub-viewer`.
2. Add or update tests. Server behavior is covered by integration tests in `tests/`. UI logic has Vitest tests next to the source files.
3. Update the docs when behavior changes. That includes this README, and [`docs/api.md`](docs/api.md) for any API change.
4. Run all the checks listed under [Checks](#checks).
5. Write commit messages in the [Conventional Commits](https://www.conventionalcommits.org/) style, like `feat(viewer): add EPUB support` or `fix(files): handle empty Range`.

A few project conventions:

- **Keep http-server compatibility.** Existing flags should behave like http-server's unless there's a documented reason. New flags go in the flag table and are marked **new**.
- **Every path goes through `safe_path`.** Any new code that turns user input into a filesystem path must use it.
- **Write routes stay locked down.** Changes to write mode must keep the header, origin, host and auth checks described above.
- **The browser decodes media.** serv doesn't transcode. A format the browser can't play should get a clear fallback, not a server-side conversion.
- **The UI follows the design system.** Tokens, type and icon rules live in [`docs/design/README.md`](docs/design/README.md).

## License

serv is released under the [MIT License](LICENSE).
