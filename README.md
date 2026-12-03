# serv

A fast, single-binary static file server with a built-in file browser and viewers. It takes
the same flags as NPM's [`http-server`](https://github.com/http-party/http-server), so it can
replace it in scripts. Any path serves the raw file, exactly like http-server. Folders get a
virtualized browser that stays smooth at 10,000+ entries, and `?view` opens a file in a viewer
for images, video, audio, PDF, Markdown, code, CSV, JSON, fonts, zip archives and HTML. It can
also accept uploads and edits in write mode, and reload pages when files change.

![serv's file browser](docs/design/screenshot.png)

<!-- Placeholder: add a screenshot of the browser at docs/design/screenshot.png. -->

## Install

```sh
cargo install --path .
```

This builds the web UI too, so it needs the tools listed under building from source.

## Build from source

You need:

- Rust 1.85 or newer
- Node 24
- pnpm

`build.rs` runs `pnpm install --frozen-lockfile` and the Vite build in `web/`, then embeds `web/dist` into the
binary. Without pnpm on PATH the build stops with an error that says so.

```sh
cargo build --release
./target/release/serv
```

**Rust-only work.** Set `SERV_SKIP_WEB_BUILD=1` to skip the Vite build. The binary then embeds
a placeholder page instead of the UI, which is fine for working on the server and its tests.

```sh
SERV_SKIP_WEB_BUILD=1 cargo test
```

**UI work.** Run a serv, then start Vite's dev server against it. Vite proxies every
`/__serv/` request except the UI's own assets to `SERV_URL`, which defaults to
`http://127.0.0.1:8080`.

```sh
cargo run -- -p 8080 ~/some/folder
pnpm --dir web dev
# or point it at another serv:
SERV_URL=http://127.0.0.1:9000 pnpm --dir web dev
```

The proxy rewrites `Host` but keeps the browser's `Origin`, so write routes refuse requests
from the dev server. Test write mode against serv's own port.

Web checks are `pnpm --dir web test` and `pnpm --dir web typecheck`.

## Usage

```sh
serv                              # ./public if it exists, else the current folder, on :8080
serv ~/Pictures                   # serve a folder
serv -p 0 .                       # any free port; the banner prints it
serv -a 127.0.0.1 -p 3000 dist    # loopback only
serv dist --spa                   # single-page app: unknown routes get index.html
serv -P http://localhost:5000 .   # proxy anything that isn't a file
serv --live-reload site           # reload open pages on change
serv -a 127.0.0.1 --write ~/inbox # accept uploads, loopback only
serv --write --username me --password secret ~/share   # write mode on the LAN
serv -S -C cert.pem -K key.pem .  # HTTPS
```

When no port is given, serv tries 8080, then each next port up to 8100. An explicit port
fails if it's busy. The banner lists the local and LAN URLs, with a QR code for the first LAN
URL.

URLs work like this:

| URL                | Response                                                    |
| ------------------ | ----------------------------------------------------------- |
| `/a/photo.jpg`     | the raw file, with Range, ETag and compression              |
| `/a/photo.jpg?view`| the viewer for that file                                    |
| `/a/`              | `index.html` if present, else the browser                   |
| `/a/?browse`       | the browser, even when `index.html` exists                  |
| `/a/file?download` | the file as an attachment                                   |

## Flags

Flags marked **new** have no http-server equivalent. A flag with an optional value takes it
only after `=`, as in `--spa=app.html`, so `serv --spa dist` serves `dist`.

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

## Keyboard shortcuts

`mod` is Ctrl, or Cmd on a Mac. Shortcuts don't fire while you're typing in a field, except
where noted.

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

## Viewers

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

Anything else gets a fallback card with download and raw-file links.

**Browser codecs.** Video and images play in the browser, so the browser decides what
decodes. No browser engine decodes HEIC or HEIF reliably, so the image viewer shows a
download card for them. HEVC (H.265) video plays only where the browser and OS support it,
such as Safari and some Chrome or Edge setups; elsewhere the viewer explains why and offers a
download. The same applies to codecs inside `.mkv` and `.avi`. serv never transcodes. With
`ffmpeg` on PATH, serv makes video thumbnails and reads video metadata.

## Write mode

`--write` adds uploads by drag and drop or file picker, new folders, rename and delete to the
browser. Every write is checked by `safe_path`, so nothing lands outside the root, and
uploads stream to a temp file that is moved into place only when complete.

The safety rules:

- **Header.** Every write request needs `X-Serv-Write: 1`. A plain form or link on another
  site can't send it.
- **Origin.** When the browser sends `Origin`, it must match the host serv was reached on.
  Cross-site requests get 403.
- **Host.** Without `--username`, writes need a URL whose host is an IP address, `localhost`
  or `*.localhost`. This blocks DNS rebinding.
- **Auth on the LAN.** `--write` on an address other than loopback won't start without
  `--username` and `--password`. The default address is `0.0.0.0`, so either add auth or
  bind with `-a 127.0.0.1`. `--unsafe-open-write` overrides this; use it only on a network
  you trust.
- **Permanent delete.** Delete removes files and folders for good. There is no trash and no
  undo. The browser asks before every delete, and a folder goes with everything in it.
- Rename never replaces an existing name. Uploads ask before overwriting.
- `--max-upload` caps the size of each upload.

## Live reload

`--live-reload` watches the root and pushes changes to open pages over Server-Sent Events
at `/__serv/livereload`. serv adds a small script to every HTML page it serves. When only
`.css` files changed, stylesheets reload in place; any other change reloads the page.
Changes are batched for 100 ms, so a build that writes many files causes one reload.

## JSON API

The web UI talks to serv through a small JSON API under `/__serv/`: info, folder listings,
search, folder sizes, media metadata, subtitles, zip browsing, thumbnails, folder downloads
and the write routes. A folder URL with `Accept: application/json` also returns its listing.
[`docs/api.md`](docs/api.md) documents every route, parameter, JSON shape and error code.

```sh
curl -H 'Accept: application/json' http://127.0.0.1:8080/
curl 'http://127.0.0.1:8080/__serv/api/search?q=invoice'
```
