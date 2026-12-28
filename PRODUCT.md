# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Stack

The user chose plain static HTML, CSS and JavaScript for the site in `site/`, with no framework and no npm dependencies at run time. Three packages at build time (`markdown-it`, `markdown-it-anchor` and `mermaid`) turn the guides in `docs/` into pages beside the landing page. The site is hosted on GitHub Pages at <https://codemonkey800.github.io/serv/>.

The app is a Rust binary with an embedded web UI from `web/`. (From `Cargo.toml` and the README.)

## Users

- Primary users are people comfortable in a terminal who want to share or look at a folder, for example to get files to a phone or another machine.
- Secondary users are developers and self-hosters comparing file servers such as `python -m http.server`, miniserve and dufs.

## Product Purpose

“A file server you can look at. One binary turns any folder into a web app you can browse, search and manage.” (From the README.)

The landing page succeeds when a visitor copies an install command.

## Positioning

serv combines a static file server with a file browser, in-browser viewers, fuzzy search and optional file management. The UI is compiled into the binary, and every file path still serves the raw file, so serv works anywhere a plain static server does. (From the README.)

## Operating Context

- Start from a terminal. Run `serv` to serve `./public` if it exists or the current folder otherwise. Pass a path to share a specific folder or a single file. The default port is 8080. The startup banner prints local and network URLs and a QR code for opening the share on a phone. (From the README.)
- Use serv on your own machine or local network to share with a phone, collect files in a drop box or preview a project. A share can also run behind a reverse proxy with logins. (From the README.)
- The package is `serv-cli` and the command is `serv`. Install via Homebrew, the shell or PowerShell installer, Cargo (`cargo binstall` for a prebuilt binary or `cargo install` to build the published crate), Docker, Scoop, Debian or RPM packages, the AUR, or from source. Prebuilt binaries cover macOS, Linux and Windows on x86_64 and arm64. Building from a source checkout also builds the UI and requires Rust, Node and pnpm. (From the README.)

## Capabilities and Constraints

- Browse in a list or thumbnail grid, sort, read the folder README, download a folder as zip, tar or tar.gz, and fuzzy-search the current folder or recursively from the root. Command-line clients can use plain listings. Open images, video, audio, Markdown, code, CSV and TSV, PDF, JSON, fonts, zip archives and HTML in browser viewers. Optional `ffmpeg` adds video thumbnails and metadata. (From the README.)
- Enable `--write` to upload, create folders, rename, move, delete and edit text in place, with a conflict check when a file changes on disk. Uploads can resume automatically in the browser or via `PATCH` in a script. On a phone, the QR code opens the share so users can upload files or take a photo straight into the folder when writes are allowed. (From the README.)
- Mount a share with read-write WebDAV and locks. Use logins and per-folder rules to give people specific access or let anyone browse while signed-in users make changes. A random route, single-file sharing and `--hide` patterns control what is available or visible. (From the README.)
- Serve a single-page app, proxy unknown paths, reload pages on file changes, use HTTPS or run under a subpath or on a Unix socket behind a reverse proxy. HTTP support includes range requests, ETags, gzip and Brotli, CORS and custom headers. (From the README.)
- Configure serv with a file or `SERV_*` environment variables. Integrate with the JSON API, request logs and the health check. The official Docker image and Linux systemd unit support running it as a service. Shell completions and a man page are available. (From the README.)
- serv listens on all IPv4 and IPv6 interfaces by default. Use `-a 127.0.0.1` to keep it local. Public-internet hardening is outside serv’s intended scope. For public exposure, the README calls for a reverse proxy with TLS, logins and the public hostname in `--allowed-hosts`. (From the README.)
- Basic auth over plain HTTP sends passwords in clear text. serv warns at startup when logins are enabled and it listens beyond loopback without TLS. Passwords passed as flags are visible in `ps`. Every login has the same rights until per-folder rules are configured. Those rules govern access through serv and do not cover hard links or the rest of the disk. Delete is permanent. (From the README.)

## Brand Commitments

- Write the product name as lowercase `serv`. Use plain, concrete language without hype. (From the README.)
- The logo is a white cloche on a purple (`#7c3aed`) rounded square. (From `web/public/favicon.svg`.)
- The embedded app’s existing look is “Sheet and biro.” (From `docs/design/README.md`.)

## Evidence on Hand

The captures and stills in `docs/images/` show the following:

- `demo.webp` shows `serv ~/Pictures` printing a URL and QR code, browsing a thumbnail grid, opening `spiral.jpg` through fuzzy search and switching through the Markdown, code and PDF viewers. `browser-grid-dark.jpg` is its still fallback showing the dark thumbnail grid. (From the README and the still.)
- `browser-list-dark.png` shows the dark list view with the folder README below the listing. (From the README.)
- `viewer-image.jpg` shows image EXIF details. `viewer-video.jpg` shows video subtitles. (From the README.)
- `viewer-markdown.png` shows a rendered Mermaid diagram. `viewer-code.png` shows Rust syntax highlighting. (From the README.)
- `viewer-csv.png` shows a filter on a 2,500-row CSV. `viewer-pdf.png` shows a report open in the PDF viewer. (From the README.)
- `viewer-json.png` shows a collapsible JSON tree. `viewer-audio.png` shows the folder playing as a playlist. (From the README.)
- `search.png` shows matching files in the fuzzy search palette. (From the README.)
- `edit.webp` shows editing and saving `server.rs`, then resolving an on-disk conflict with Overwrite. `edit.png` shows the conflict warning in the editor. (From the README and the still.)
- `resume.webp` shows a video upload interrupted by a dropped connection, resuming from the same point and completing. `resume.png` shows the queue in the Resuming state after the connection drops. (From the README and the still.)
- `phone.webp` shows opening the share on a phone via QR code, taking a photo and uploading it into the folder. `phone.jpg` shows the phone’s grid and upload queue. (From the README and the still.)
- `terminal.png` shows the startup banner with local and network URLs and a QR code. (From the README.)
- `plain-listing.png` shows a Documents folder in lynx with file names, sizes and modified times. (From `docs/file-browser.md`.)
- `write-upload.png` shows the write-mode controls and an upload queue with one file done and three in progress. (From `docs/write-mode.md`.)
- `social-preview.png` shows the serv name and logo, the `serv ~/Pictures` command and a dark thumbnail grid. (From the image itself.)

The feature comparison was checked against miniserve 0.35.0, dufs 0.47.0 and Python 3.15 in December 2026. (From `docs/comparison.md`.)

No testimonials, user or download counts, benchmarks or pricing are available to cite. Future work must not invent them. serv is released under the MIT License. (From the planning brief, the README and `LICENSE`.)

## Product Principles

1. Start with the folder or file the user already has. Keep serving it a one-command job, with the UI included in the binary.
2. Make files easy to inspect with thumbnails, search and viewers while keeping raw URLs usable by ordinary HTTP clients.
3. Treat phone sharing as a first-class workflow. The startup URL and QR code get people to the folder, where they can browse or upload when permitted.
4. Make write access deliberate and describe the operating limits plainly, including network exposure and permanent deletion.
5. Show what serv does with real captures and documented comparisons. Make the install command easy to copy.
