<p align="center">
  <img src="web/public/favicon.svg" width="96" height="96" alt="serv logo">
</p>

<h1 align="center">serv</h1>

<p align="center">
  <b>Share, browse and manage files from any folder. One binary, with a file browser, viewers and search built in.</b>
</p>

<p align="center">
  <a href="https://github.com/codemonkey800/serv/actions/workflows/ci.yml"><img src="https://github.com/codemonkey800/serv/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/codemonkey800/serv/releases/latest"><img src="https://img.shields.io/github/v/release/codemonkey800/serv" alt="Latest release"></a>
  <a href="https://crates.io/crates/serv-cli"><img src="https://img.shields.io/crates/v/serv-cli" alt="crates.io"></a>
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Linux%20%7C%20Windows-blue" alt="Platforms: macOS, Linux, Windows">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/codemonkey800/serv" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#features">Features</a> ·
  <a href="#why-serv">Why serv</a> ·
  <a href="docs/api.md">API</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

```sh
brew install codemonkey800/tap/serv-cli   # or: cargo binstall serv-cli
serv ~/Pictures
```

<picture>
  <source type="image/webp" srcset="docs/images/demo.webp">
  <img src="docs/images/browser-grid-dark.jpg" alt="Demo: serv ~/Pictures prints a URL and QR code, then the browser shows a grid of thumbnails, fuzzy search opens spiral.jpg in the image viewer, and quick cuts show the Markdown, code and PDF viewers">
</picture>

serv turns a folder, or a single file, into a web app. Point it at one and you get a file browser, viewers for most file types, fuzzy search and, when you allow it, uploads and file management. Use it to share a folder with your phone, collect files in a drop box, preview a project, or put a share behind a reverse proxy with logins. Every path still serves the raw file, so it also works anywhere a plain static server does.

## Highlights

- **One binary, no runtime.** The web UI is compiled into the executable. There is nothing else to install or ship.
- **A real file browser.** List and grid views with thumbnails, sorting and filters, the folder's README underneath, a default sort and a title of your choosing, and folder downloads as zip, tar or tar.gz, or as a `curl` or `wget` command to copy. It stays smooth past 10,000 entries. curl, lynx and `wget -r` get plain listings.
- **Viewers for most file types.** Images, video, audio, PDF, Markdown, code, CSV, JSON, fonts, zip archives and HTML, each with a SHA-256 checksum button.
- **Fuzzy search.** Press `/` to search the folder you're in, or everything under the root.
- **Share one file.** `serv report.pdf` serves that file, with its viewer one `?view` away, and nothing else in its folder.
- **Links nobody can guess.** `--random-route` puts the share under a random path that is new on every start.
- **Write mode.** Uploads, new folders, rename, move, delete and text editing with one flag, or one switch each, which can be limited to one folder. Guarded by safety checks. An upload whose name is taken can keep both files. On a phone, Upload can take a photo or record a video straight into the folder. **New paste** saves text as a file, **New file** and **Edit** create and change text files in the browser, and scripts can upload with plain `curl -T`. A big upload [resumes](#resumable-uploads) after a dropped connection instead of starting again.
- **Per-folder permissions.** Let anyone look and only signed-in users change things, or give each person a folder. Logins can live in a file with `--auth-file`.
- **WebDAV.** `--webdav` mounts the folder in Finder, Windows, rclone or davfs2, read-write for signed-in users who may write: save, rename, move, copy, delete and lock, with the same per-folder permissions.
- **Ready for a server.** A TOML config file, a hardened systemd unit in the Linux packages, a health check endpoint, an official Docker image, JSON or custom request logs written to a file, shell completions and a man page, and `--path-prefix /files` or a Unix socket to run behind a reverse proxy.
- **A complete static server, too.** IPv4 and IPv6 out of the box, SPA mode, proxy fallback, live reload, compression, CORS, HTTPS, custom response headers, multiple logins with hashed passwords, and `--hide` to keep names like `*.key` or `node_modules` out of sight.

## Why serv

There are plenty of good file servers. serv is for when you want to *look at* what you're serving, and manage it, not just list it.

| | serv | [miniserve](https://github.com/svenstaro/miniserve) | [dufs](https://github.com/sigoden/dufs) | `python -m http.server` |
| --- | --- | --- | --- | --- |
| Single binary, no runtime | ✅ | ✅ | ✅ | Needs Python |
| Grid view with thumbnails | ✅ Images and video | — | — | — |
| In-browser viewers | ✅ 12 kinds | README only | Plain-text editor | — |
| Search | Fuzzy, recursive | Name filter, one folder | Recursive name match | — |
| Upload, rename, move, delete | ✅ | Upload, new folder, delete | ✅ | — |
| Download a folder | Zip, tar or tar.gz | Tar or zip | Zip | — |
| Live reload | ✅ | — | — | — |
| Serve a single file | ✅ With its viewer | ✅ | ✅ | — |
| Hide names by pattern | Hidden and refused | — | Hidden, still downloadable | — |
| SPA and proxy fallback | Both | SPA | SPA | — |
| Serve under a subpath | ✅ | ✅ | ✅ | — |
| Random, unguessable URL path | ✅ | ✅ | — | — |
| Unix socket | ✅ | — | ✅ | — |
| Precompressed `.gz`/`.br` files | ✅ | — | — | — |
| QR code for your phone | ✅ | ✅ | — | — |
| WebDAV | ✅ Read-write, with locks | Read-only | ✅ | — |
| Multiple users or per-path permissions | ✅ | Multiple users | ✅ | — |
| Limit writes to a folder | ✅ | Uploads only | ✅ | — |
| Upload with `curl -T` | ✅ | Multipart form only | ✅ | — |
| Resume an interrupted upload | ✅ Automatic in the browser, or `PATCH` | — | ✅ `PATCH` append | — |
| Edit text files in the browser | ✅ With a conflict check | — | ✅ | — |
| Custom response headers | ✅ | ✅ | CORS only | — |
| Request log format | Presets, JSON or a template, to a file | On or off | Template or JSON, to a file | Fixed |
| Hashed passwords | SHA-256 or SHA-512 | SHA-256 or SHA-512 | SHA-512 crypt | — |

Need only a quick listing with nothing to install? `python -m http.server` is already on most machines. Comparison checked against miniserve 0.35.0, dufs 0.47.0 and Python 3.15, in December 2026.

## Install

The package is `serv-cli` and the command it installs is `serv`. Prebuilt binaries cover macOS, Linux and Windows on x86_64 and arm64.

**Homebrew** (macOS, Linux)

```sh
brew install codemonkey800/tap/serv-cli
```

**Shell installer** (macOS, Linux). It puts `serv` in `~/.local/bin`, so make sure that folder is on your `PATH`.

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/codemonkey800/serv/releases/latest/download/serv-cli-installer.sh | sh
```

**Cargo.** `cargo binstall` downloads the prebuilt binary. `cargo install` builds it, and needs only Rust, because the crate ships the compiled web UI.

```sh
cargo binstall serv-cli
cargo install serv-cli
```

**Docker** (`linux/amd64` and `linux/arm64`). Serves the current folder, read-only, on <http://localhost:8080>. Tags, Compose, reverse proxy and Kubernetes setups are in [`docs/docker.md`](docs/docker.md).

```sh
docker run --rm -p 8080:8080 -v "$PWD:/data:ro" ghcr.io/codemonkey800/serv
```

<details>
<summary><b>Windows, Linux packages, AUR and building from source</b></summary>

**PowerShell installer** (Windows). It puts `serv.exe` in `.local\bin` under your home folder.

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/codemonkey800/serv/releases/latest/download/serv-cli-installer.ps1 | iex"
```

**Scoop** (Windows)

```powershell
scoop bucket add codemonkey800 https://github.com/codemonkey800/scoop-bucket
scoop install serv-cli
```

**winget.** Not available yet. Follow [#2](https://github.com/codemonkey800/serv/issues/2) if you want it.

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

**Nix.** Not in nixpkgs yet. Follow [#3](https://github.com/codemonkey800/serv/issues/3) if you want it.

**From source.** The build also compiles the web UI, so you need Rust 1.85 or newer, Node 26 and pnpm.

```sh
git clone https://github.com/codemonkey800/serv
cd serv
cargo install --path .
```

Or install straight from GitHub: `cargo install --git https://github.com/codemonkey800/serv`.

The Linux packages and archives are static builds for x86_64 and aarch64.

The `.deb`, `.rpm` and AUR packages also install a `serv@.service` systemd unit. See [`docs/systemd.md`](docs/systemd.md).

Homebrew and the Linux packages (`.deb`, `.rpm` and AUR) also install shell completions and the man page. For other installs, see [Shell completions and man page](#shell-completions-and-man-page).

</details>

`ffmpeg` is optional. When it's on your `PATH`, serv adds video thumbnails and video metadata.

## Quick start

```sh
serv                                         # serve ./public if it exists, else the current folder, on :8080
serv ~/Pictures                              # serve a folder
serv report.pdf                              # share one file, and nothing else in its folder
serv -p 0 .                                  # pick any free port; the banner prints it
serv dist --spa                              # single-page app: unknown routes get index.html
serv --live-reload site                      # reload open pages when files change
serv -a 127.0.0.1 --write ~/inbox            # accept uploads, loopback only
serv --auth alice:pw1 --auth bob:pw2 ~/share # two logins
serv --random-route ~/share                  # share under a random path that is new on every start
serv --config serv.toml                      # settings from a config file
curl 'http://127.0.0.1:8080/?simple'         # list a folder from the shell
curl -u me -T notes.txt http://127.0.0.1:8080/inbox/notes.txt   # upload from a script, with a login and --write
```

<p align="center">
  <img src="docs/images/terminal.png" alt="serv's startup banner with local and network URLs and a QR code" width="560">
</p>

When you don't give a port, serv tries 8080 and then each port up to 8100. If you do give one and it's busy, serv exits with an error. The banner lists a URL for every address serv listens on, IPv4 first, then IPv6. The QR code is for the first network URL, so you can open it on your phone.

<picture>
  <source type="image/webp" srcset="docs/images/phone.webp">
  <img src="docs/images/phone.jpg" alt="Demo: serv --write --auth you:pw ~/Pictures prints a URL and QR code, then a phone opens the folder as a grid, taps Upload and Take photo, the upload queue fills, and image.jpg appears first in the grid">
</picture>

## Features

### File browser

Folders open in a browser with list and grid views. Grid view shows thumbnails for images, and for videos when ffmpeg is available. You can sort by name, size, date or kind, filter by kind, show hidden files, and download any folder as a zip, a tar or a gzipped tar. The same menu copies a ready-to-run `curl` or `wget` command for the folder, written for POSIX shells (sh, bash, zsh and fish), with a `USER` placeholder when logins are on, so the password is asked for and never lands in your shell history. Rows are virtualized, so folders with tens of thousands of entries scroll smoothly. A symlink shows a link icon, and the list and grid also show where it points, as a path relative to the served folder. Paths outside the served folder are never shown.

A folder's README (`README.md`, `README.markdown`, `README.mdx`, `README.txt` or `README`) shows below the listing. Markdown is rendered and sanitized like the Markdown viewer, relative links and images resolve against the folder, and the panel collapses (serv remembers the choice). Use `--no-readme` to turn it off.

`--title 'Family photos'` labels the share. The text replaces `serv` as the page title and in the browser's header, the banner prints it as a `Title:` line, and the plain listing (`?raw`) puts it before `Index of /path`. It is a label only, so download names and the WebDAV name stay the folder's name. An empty title (or one with nothing visible, like only zero-width characters), or one with a line break, another control character or a text-direction control, stops serv with an error. An empty `SERV_TITLE` is ignored, like every variable.

`--sort date` opens every folder newest first. The values are `name` (the default), `size`, `date` and `kind`. `--order asc` or `--order desc` sets the direction. Without `--order`, `name` and `kind` run ascending and `size` and `date` run descending (largest and newest first), as when you pick that column in the browser; `--order` alone applies to `name`. This is only the starting order: any change in the sort menu (the column, the direction or the "Folders first" toggle) sets that visitor's order from then on, kept by their browser and shared by every page on that origin, and it wins over the flags. The plain listings (`?raw` and `?simple`) use the same order. Folders always stay first.

![serv's file browser in list view with the dark theme, with the folder's README below the listing](docs/images/browser-list-dark.png)

Clients without JavaScript get a plain listing. `?raw` on a folder URL gives a server-rendered page with ordinary links that lynx, w3m and `wget -r` can walk. A symlink's row ends in ` -> /target`, or ` (link)` when there is no target to show. `?simple` gives the names alone, one per line. Both follow the same rules as the browser: logins, `--no-dotfiles`, `--hide`, symlinks and `-d false`.

`--hide` keeps names out of sight: a name that matches is left out of listings, search, folder sizes and zip and tar downloads, and gives 404 when someone asks for it. Each pattern is matched against one file or folder name, never a path, at any depth, so `--hide node_modules` covers every `node_modules` folder in the tree. Patterns use `*`, `?` and `[...]`. Commas separate patterns, so a pattern can't contain one, and a pattern with a `/` or braces stops serv with an error. Case is ignored, so `*.key` also hides `SERVER.KEY`. Case folding follows Unicode, so `ärger*` also hides `Ärger.txt`. `?` and `[...]` count one byte, so `?` doesn't match a single non-ASCII character, and `caf[éè].txt` won't match `café.txt`. As with `--no-dotfiles`, a symlink with a visible name that points into a hidden folder still works, and only its target is withheld from listings.

```sh
lynx 'http://127.0.0.1:8080/?raw'
wget -r -l inf -np -nH --cut-dirs=1 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' -P 'photos' 'http://127.0.0.1:8080/photos/?raw'
curl 'http://127.0.0.1:8080/photos/?simple'
```

The `wget` line is what the **Copy command** menu item produces. `-l inf` lifts wget's default depth limit of 5, `-e robots=off` keeps it going when you run serv with `--robots`, and `-nH --cut-dirs=1 -P 'photos'` puts the mirror in one `photos` folder instead of `127.0.0.1:8080/photos/`. `--accept-regex` keeps wget to real files and the folders' `?raw` listings, so a link like `style.css?v=2` in an HTML file doesn't save a junk copy. Raise `--cut-dirs` by one for each segment of a `--path-prefix`. The command is written for POSIX shells (sh, bash, zsh and fish) and GNU Wget 1.x. wget2 mirrors nothing when the folder's path needs percent-encoding, such as a space. Wget 1.x also turns `%25XX` back into `%XX`, so it fails or skips a file whose name holds a literal `%` followed by two hex digits (such as `100%25.txt`); the `curl` archive items copy those names correctly. With `--live-reload` on, wget's copies of `.html` files carry the script serv injects, while the `curl` archives hold the original bytes.

<p align="center">
  <img src="docs/images/plain-listing.png" alt="lynx showing serv's plain listing of a Documents folder, with file names, sizes and modified times" width="600">
</p>

### Viewers

Add `?view` to any file URL, or click a file in the browser, to open it in a viewer. The left and right arrow keys move to the previous and next file in the folder. Every file viewer, except for entries inside an archive, has a checksum button that shows the file's SHA-256 and copies it.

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

`--write` turns the browser into a simple file manager. You can drag and drop files or pick them to upload, create folders, rename, move, and delete. To move something, drag a row onto a folder, or use "Move to…" in its menu. Uploads show live progress, speed and time left, and you can cancel them.

On a phone or tablet, Upload also offers **Take photo** and **Record video**. Each opens the camera and uploads the shot into the folder you're in. It needs only `--allow-upload`, and a shot whose name is taken is kept under a numbered name instead of replacing the old one. Scan the QR code in the startup banner to open the server on your phone.

**New paste** saves text as a file without making one first. Paste or type into the box, name it or let serv name it by the time, and it is saved as a `.txt` file in the folder you're in and opened in the viewer. It is in the header, in the Upload menu on a phone, and on `Shift+P`. It needs only `--allow-upload`, and it never replaces a file: a taken name gets a numbered copy.

**Edit** changes a code, text or Markdown file in place. Open the file in the viewer and press `E` or the Edit button, and the viewer becomes an editor; `mod+S` saves, and Esc leaves the field. A code file keeps its syntax highlighting and line numbers while you edit, and follows the viewer's Wrap switch; text and Markdown files are edited as plain text. **New file** makes an empty or short text file with a name you choose, and is in the header, in the Upload menu on a phone, and on `Shift+F`. Both need only `--allow-edit`, with no `--allow-upload`, `--allow-delete` or `--allow-mkdir`, and both go through `PUT /__serv/api/fs/edit` ([`docs/api.md`](docs/api.md#write-routes)). The limits are enforced by the server, not just hidden in the UI:

- **UTF-8 text of at most 1 MiB**, or `--max-upload` when that is smaller. A file over the limit, a binary file, one that isn't UTF-8 and a symlink stay read-only, and the viewer says why. `--allow-edit` is not a way to upload a photo or replace a big file.
- **No silent overwrite.** A save is checked against the version the editor loaded (`If-Match`). If the file changed meanwhile, the editor says so and offers **Reload** (drop your changes), **Overwrite** (save yours anyway) or **Keep editing**.
- **Mode kept.** A saved file keeps its permission bits, so a script stays executable. The owner becomes serv's user, as with an upload that replaces a file.
- **Line endings and BOM.** A file that is all CRLF is saved as CRLF, and a BOM stays. A file that mixes endings is saved as LF, and the editor warns first.
- **Unsaved changes are guarded.** Closing the viewer, stepping to another file and leaving the page ask you to save or discard first. The browser's Back button is not intercepted.
- **New file never replaces.** A taken name is refused with 409 `conflict`.

Editing is for the code, text and Markdown viewers. JSON, CSV and HTML files have no Edit button. With `--gzip` or `--brotli`, a file that has a precompressed copy can't be edited, because that copy is what visitors get.

<picture>
  <source type="image/webp" srcset="docs/images/edit.webp">
  <img src="docs/images/edit.png" alt="Edit in place: server.rs is open in the code viewer, and a click on Edit turns it into an editor that keeps the syntax highlighting and line numbers. The view zooms in on the /healthz route, where a double-click selects &quot;ok&quot;, &quot;healthy&quot; is typed over it and &quot;unsaved changes&quot; appears. ⌘S saves: the file size changes from 742 B to 747 B, the note clears and a Saved toast appears. The file then changes on disk, and the next edit and ⌘S show a red bar, &quot;This file changed elsewhere since you opened it&quot;, with Reload, Overwrite and Keep editing. A click on Overwrite saves anyway.">
</picture>

![Write mode with New folder, New file, New paste and Upload in the header, and an upload queue with one file done and three in progress](docs/images/write-upload.png)

To allow only some of that, use `--allow-upload`, `--allow-mkdir`, `--allow-rename`, `--allow-delete` and `--allow-edit` instead. `--write` is all five. For an upload-only drop box:

```sh
serv -a 127.0.0.1 --allow-upload ~/inbox
```

To limit a switch to one folder, give it the folder with `=`: `--allow-upload=inbox` lets callers upload under `/inbox` and nowhere else. The rest of the share stays read-only, and a write outside the folder gets 403 `forbidden`, with a message like `upload is not allowed in /`. The folder is relative to the served folder (an absolute path is not read from the disk's root), and the switch must be written with `=`, because `--allow-upload inbox` serves `inbox` with uploads allowed everywhere. Switches can differ by folder:

```sh
serv -a 127.0.0.1 --allow-upload --allow-delete=trash ~/share   # upload anywhere, delete only under /trash
```

The folder must exist when serv starts, and neither it nor any folder on the way to it can be a symlink. A folder named by a switch, and every folder above it, can't be renamed or deleted through serv by anyone, because that would change which folder the rule covers. A switch with a folder never lets a write through a symlink that leads out of the folder. Rename and delete of a symlink itself are judged by the folder that holds it. `--write` has no folder form.

The browser hides the actions that aren't allowed, and the server refuses them with 403. Uploading into folders that don't exist yet also needs `--allow-mkdir`, and replacing an existing file also needs `--allow-delete`. Keeping both files when a name is taken needs only `--allow-upload`. Every safety check below applies to each switch.

#### Upload from a script

A `PUT` on a file's own path saves the body as that file, so plain `curl -T` works, with no header to add:

```sh
curl -u me -T notes.txt http://192.168.1.20:8080/inbox/notes.txt
curl -u me -T notes.txt http://192.168.1.20:8080/inbox/      # curl adds the file name
curl -u me -T notes.txt -H 'If-None-Match: *' http://192.168.1.20:8080/inbox/notes.txt   # never replace
```

It is the same upload as the browser's, so every rule above applies: it needs a login and `--allow-upload`, plus `--allow-delete` to replace a file and `--allow-mkdir` for folders that don't exist yet. A new file answers `201 Created` with a `Location` and an `ETag`, and a replaced one `204 No Content`. `?onConflict=fail` or `?onConflict=rename` changes what happens when the name is taken. `If-Match`, `If-None-Match` (including `*`) and `If-Unmodified-Since` are honoured and fail with 412. The door is on only when a login is defined, some folder allows `upload`, there is no `-P`, and you serve a folder. There is no flag for it, and without those it stays the usual 405. Details are in [`docs/api.md`](docs/api.md#put-on-a-files-own-path). With `--webdav`, `PUT /dav/...` is the [WebDAV](#webdav) one instead, with its own rules. With `--gzip` or `--brotli`, the `ETag` of a `GET` that got a precompressed sibling works in `If-Match` too.

To read a file, edit it and save it back, mind `--live-reload`: it adds a script tag to the HTML that `GET` returns (and `?download` and `?raw` don't remove it), so a round trip would write the tag into your file. Fetch the original bytes from `/dav/<path>` with `--webdav` instead (`curl -u me http://192.168.1.20:8080/dav/inbox/page.html`), and save to the plain path.

#### Resumable uploads

A large upload survives a flaky connection or a laptop that went to sleep. The browser does it by itself: when the connection drops, the row in the upload queue shows **Resuming…**, waits, asks serv how many bytes it already has and sends only the rest. Cancel, and Skip on a name conflict, free what was kept. Reloading the page starts the file again.

<picture>
  <source type="image/webp" srcset="docs/images/resume.webp">
  <img src="docs/images/resume.png" alt="Demo: Upload sends launch-video.mp4 into the docs folder. Partway through, the connection drops and the queue row shows 1.6 MB of 3.4 MB, Resuming… with a grey bar. The connection comes back, the bar turns blue and carries on from the same point, the row says Done and the file appears in the list">
</picture>

From a script, send the file with `PATCH`, the position of the first byte in `Upload-Offset` and the file's whole size in `Upload-Length`. `HEAD` with `?upload` says how far serv got (curl needs `-I` for it):

```sh
size=$(stat -c %s big.iso)
tok="$(stat -c %s-%Y big.iso)"   # size and mtime: another version of the file gets another upload
off=$(curl -u me -sI -H "Upload-Token: $tok" 'http://192.168.1.20:8080/inbox/big.iso?upload' | awk 'tolower($1)=="upload-offset:"{print $2+0}')
tail -c +$((off + 1)) big.iso | curl -u me -X PATCH -T - \
  -H "Upload-Token: $tok" -H "Upload-Offset: $off" -H "Upload-Length: $size" http://192.168.1.20:8080/inbox/big.iso
```

Run the same two commands again after an interruption and it continues where it stopped. serv holds the bytes that arrived in a hidden `.serv-upload-<id>.part` file in the target folder, which is never listed, served, searched or downloaded, and moves it into place when the last byte is there. The permissions and the rules for a taken name are those of a normal upload. A `PATCH` on a file's own path is on in the same cases as `curl -T` (a login, `--allow-upload`, no `-P`), and the browser's one also works for anonymous `--write` on localhost.

An upload nobody finishes is deleted after `--upload-expiry`, `24h` by default (`30m`, `12h`, `7d`; also `SERV_UPLOAD_EXPIRY` and `upload-expiry` in the config file). Each chunk starts the time again. The wire format, the answers for every case and the details are in [`docs/api.md`](docs/api.md#resumable-uploads).

Write mode is built to be safe by default:

- **Root only.** Every write path is checked, so nothing lands outside the served folder. Writes never follow symlinks.
- **Atomic uploads.** Uploads stream to a temp file and move into place only when complete. A resumable upload's temp file is hidden and kept until it is finished or expires.
- **Cross-site protection.** Write requests to the API need an `X-Serv-Write: 1` header, which a form or link on another site can't send. A `PUT` on a file's own path needs a login instead, never serves a visitor who isn't signed in (even with `--anonymous`), and is refused with 403 when the browser's `Origin` or `Sec-Fetch-Site` says it came from another site. serv never approves a CORS preflight for it, even with `--cors`. When the browser sends `Origin`, it must match the host, on both. The `PUT` is off without a login and with `-P`.
- **DNS rebinding protection.** For a request that isn't signed in, writes only work through an IP address, `localhost` or `*.localhost`.
- **Auth on the network.** `--write` or any `--allow-*` flag on a non-loopback address won't start without a login: `--auth`, or `--username` and `--password`. The default addresses are every interface over IPv4 and IPv6 (`0.0.0.0` and `::`), so either add auth or bind with `-a 127.0.0.1`. A Unix socket counts as local, like loopback. `--unsafe-open-write` skips this check. Use it only on a network you trust.
- **No silent overwrites.** Rename and move check that the name is free just before they rename, and never replace an existing name unless another request takes the name in that instant. Uploads ask before they overwrite, and can keep both files under a numbered name such as `photo (1).jpg`.
- **Size limits.** `--max-upload` caps the size of each upload.
- **File modes.** `--upload-mode 644` gives every uploaded file that mode, whatever the umask is, so another service can read it. Without the flag the umask decides. Folders always follow the umask. Unix only: on Windows serv stops with an error.

> [!WARNING]
> Delete is permanent. There is no trash and no undo. The browser asks before every delete, and deleting a folder removes everything in it.

### Logins

Basic auth protects every route, including the API and WebDAV, except the [health check](#health-check). With [`--anonymous`](#permissions) or an `[[access]]` rule that gives `anyone` something, visitors who aren't signed in can reach what the rules allow, and a wrong password is still a 401. Add one login per person:

```sh
serv --auth alice:pw1 --auth bob:pw2 ~/share
```

To keep a password off the command line, hash it first:

```sh
serv --hash-password                 # asks for the password, prints sha256:<hex>
serv --auth alice:sha256:<hex> ~/share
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

- **`--auth USER:PASS`** adds a user. Repeat it for more. The name ends at the first `:`, so a password may hold more colons. `PASS` can be a hash, as below.
- **`SERV_AUTH`** holds the same `USER:PASS` values, one per line, and keeps the passwords out of the process list. `--auth` on the command line replaces it.
- **`--auth-file FILE`** (or `SERV_AUTH_FILE`, or the `auth-file` config key) adds the users in a file, one `USER:PASS` per line, taken as `--auth` takes it. Blank lines and lines that start with `#` are skipped. There are no inline comments and nothing is trimmed, so a `#` or a space later in a line is part of the password. A name that starts with `#` has to be given with `--auth`. The file adds to `--auth`, the shorthand and `[[user]]` entries, and a name defined twice is an error. A bad line is reported with the file and line number, never the password. serv reads the file once at startup, so restart it after you edit the file. A file with no users stops serv, and so does a file inside the served folder, where `/users` would be downloadable. On Unix, serv warns when group or others can access the file: run `chmod 600` on it.
- **`--username` and `--password`** are the shorthand for one user. They combine with `--auth`, and the shorthand user comes first.
- **`[[user]]` entries** in a [config file](#config-file) add more users. They combine with the flags.
- **Hashed passwords.** Anywhere a password is accepted, you can give its SHA-256 or SHA-512 hash instead, as `sha256:<hex>` or `sha512:<hex>`, so the password itself stays out of the shell history, the process list and the config file. It works in `--auth`, `SERV_AUTH`, the auth file, `--password`, `SERV_PASSWORD`, the `auth` and `password` config keys and `[[user]]` entries. The hex can be upper or lower case, and so can the scheme name. `serv --hash-password` makes one: it asks for the password twice without showing it, then prints `sha256:<hex>`. `--hash-password=sha512` prints a SHA-512 hash. The scheme name is case-insensitive. When stdin is not a terminal, serv reads it to its end instead, which is how you script it. Nothing is hidden then, and the input is one line (one trailing newline is allowed). An empty password, a second line or input that isn't UTF-8 is an error. So is a control character, such as a tab, in either mode. `--hash-password` ignores the `SERV_*` variables. To hash by hand, use `printf %s 'pw' | sha256sum | cut -d' ' -f1` (or `sha512sum`) and put `sha256:` (or `sha512:`) in front. Use `printf`, not `echo`: `echo` adds a newline, and the hash of `pw\n` is a different hash.
- **A password that starts with `sha256:` or `sha512:` is always a hash.** If what follows isn't exactly 64 (or 128) hex characters, serv refuses to start rather than treat the text as a password. This is a change: such a password used to work as plain text. If your real password starts that way, give its hash instead. A hash can stand for any password.
- **Same rights for everyone, unless you set rules.** By default every user can do what any other can, and a write switch limited to a folder with `--allow-upload=DIR` holds for every user. To give people different rights, see [Permissions](#permissions).
- **Username rules.** A name can't be empty, can't contain `:` or control characters (a newline, say), can't be `anyone` or `users`, can't be `sha256` or `sha512` in any case (so `--auth sha256:<hex>` with the `USER:` part left out is refused, not read as the user `sha256`), and can only be defined once. Reserved names are case-sensitive, so `Anyone` is allowed. serv checks them at startup and exits with an error that names the user, never the password.
- **Reserved names.** `--username anyone` and `--username users` used to work. They now stop serv, because later releases use those names for groups of callers.
- **Without a login.** When no user is defined, serv ignores the `Authorization` header.
- **The login isn't forwarded.** With a login defined, serv removes the `Authorization` header from a signed-in request before `-P` sends it upstream, so your users' passwords never reach the proxied app. With no login defined, the header goes through untouched, so an upstream's own bearer tokens still work.
- **The request log shows who signed in.** The name comes after the IP, when `--log-ip` is on. A request that isn't signed in, including a failed login, gets no name. Lines are written when serv answers, not when the request arrives. Other [log formats](docs/logging.md) name the user in `$remote_user`, and are written when the response ends.

```text
[Tue Dec 01 2026 18:00:00 GMT+0000] 10.0.0.2 alice "GET /a.txt" "curl/8"
[Tue Dec 01 2026 18:00:01 GMT+0000] 10.0.0.2 "GET /a.txt" "curl/8"
```

### Permissions

Use `--anonymous` to let anyone look while only signed-in users change things:

```sh
serv --auth me:pw --write --anonymous ~/share
```

Visitors who aren't signed in can browse and read everywhere. `me` can also upload, create, rename, move and delete. To open only one folder to visitors, give it with `=`: `--anonymous=pub` makes `/pub` public and keeps the rest behind the login. The folder is relative to the served folder, and the value needs the `=`, because `--anonymous pub` serves `pub`. `--anonymous` needs at least one user, and takes one folder.

- **Sign in.** The header shows a **Sign in** link when you aren't signed in, and your name when you are. The link goes to `/__serv?login&next=/path`: the browser asks for a login, then lands on `next`. There is no sign-out: serv keeps no session, and the browser decides how long it remembers the login. Scripts and curl just send `-u me:pw` with any request. `/__serv?login` answers 404 when no user is defined.
- **What a visitor gets.** A visitor holds only what a rule grants `anyone`. `--anonymous` grants `read`. Without it, the login is needed for every route, as before.

#### Rules in the config file

For more than one folder, or more than one kind of person, write `[[access]]` rules in a [config file](#config-file). Each rule is a folder and a table of grants:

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
| `path` | A folder, relative to the served folder. It must exist, and neither it nor any folder on the way can be a symlink |
| Operations | `read`, `upload`, `mkdir`, `rename`, `delete`, `edit`. `write` is the last five, and `all` is all six |
| A grant | One operation, or a list of them: `alice = ["read", "upload"]` |
| Upgrading | `all` now includes `edit`. A grant spelled out as exactly `read`, `upload`, `mkdir`, `rename`, `delete` is no longer `all`: that user can't edit, and their uploaded pages are sandboxed. Add `edit`, or write `write` or `all`, to keep full rights |
| `anyone` | Everyone, including visitors who aren't signed in |
| `users` | Everyone who is signed in |
| A user's name | That one user. It must be defined, or serv refuses to start |

- **The closest rule wins, whole.** A request is judged by the rule with the longest matching folder, and only that rule. A deeper rule doesn't add to the one above it, it replaces it. So name your admin in every rule: a rule that leaves `alice` out locks her out.
- **There is always a rule for `/`.** When the file has none, the flags build it: the default group gets `read`, `--write` and the `--allow-*` switches add their operations, and `--anonymous` adds `anyone = read`. A flag aimed at `/` and a `/` rule in the file is an error, and so is any flag with `=DIR` next to rules. Write that rule in the file.
- **Global flags still cap rules.** `--hide`, `--no-dotfiles`, `-d false` and `--follow-external-symlinks` apply on top.
- **Mistakes stop serv.** A missing or symlinked folder, an undefined user, two rules on one folder, and a setup nobody could get into (no user, and no rule that gives `anyone` anything) are all startup errors. The banner prints the rule table.

#### What a caller without `read` sees

- **Left out.** A folder the caller can't read is missing from listings (the browser, `?raw`, `?simple` and WebDAV), search, folder sizes, folder downloads (zip, tar and tar.gz) and live reload. A symlink is judged at its target.
- **Refused when asked for directly.** The answer is 401 for a visitor when a login exists, and 403 for a signed-in user, with a message like `read is not allowed at /private/s.txt`. It is never a 404, so a browser still prompts on a link someone shared. A file that doesn't exist in such a folder is refused the same way, so the answer reveals nothing.
- **Search.** Search never fails for its folder. It just returns no results for what the caller can't read.
- **Checked twice.** `read` is checked on the path as asked and on the real location, so a symlink from a public folder into a private one doesn't open it.
- **Caches.** With `-c`, a signed-in response gets `Cache-Control: private`, so a shared cache doesn't hand it to a visitor.

#### Drop box

Give `anyone` `upload` and nothing else, and visitors can put files in a folder without seeing what is there (`/drop` above). Three limits apply:

- **API only.** The folder page and the listing need `read`, so a visitor who opens `/drop/` gets a 401. Upload with `fs/upload`. `curl -T` needs a login, so it is not for visitors.
- **Off loopback, it needs `--unsafe-open-write`.** A rule that gives `anyone` a write operation counts as an open write, so on the default addresses serv refuses to start without it.
- **An IP address or `localhost` in the URL.** Writes that aren't signed in are refused for any other host name, whatever the rule says.

A name that is taken answers 409, so a visitor can learn that a name exists. With `onConflict=rename` the answer is a numbered name, which tells them the same.

#### Other things to know

- **Folders with a rule can't be renamed, moved or deleted.** That includes a folder that holds one, because the change would move the folder a rule covers. A rule's folder and every folder above it are pinned.
- **Uploaded pages are sandboxed where a limited caller can upload or edit.** In a folder where some caller holds `upload` or `edit` without holding everything (or while someone who can open the page holds more somewhere else), raw files that can run script as a page (HTML, SVG and the like) are sent with `Content-Security-Policy: sandbox`. Scripts in those pages don't run, which includes the live-reload script. Images, audio, video, fonts and PDF are left alone, and so is a setup where every caller has the same rights, such as `--allow-upload` with no users. This keeps a planted page from acting with a signed-in visitor's login.
- **WebDAV always asks for a login once a user is defined.** Clients mounting `/dav/` don't send credentials unasked, so an anonymous request under `/dav/` gets a 401 with a challenge, even when `anyone` can read. After signing in, a rule's `read` decides what a client lists and reads.
- **Not covered.** Rules decide who may do what through serv. Hard links and the targets of `--follow-external-symlinks` links aren't checked.

The full design, with the reasons for each choice, is in [`docs/access-control.md`](docs/access-control.md). Routes and error codes are in [`docs/api.md`](docs/api.md).

### Random route

`--random-route` serves everything under a random URL path that is new on every start, so you can share a link that nobody can guess:

```sh
serv --random-route ~/share
```

```text
serv v0.1.0
  Root:     /home/me/share
  Local:    http://127.0.0.1:8080/3f9a1c0e5b7d48a2c6e1f0b9d8a7c6e5/
  Network:  http://192.168.1.5:8080/3f9a1c0e5b7d48a2c6e1f0b9d8a7c6e5/
  Route:    /3f9a1c0e5b7d48a2c6e1f0b9d8a7c6e5/ (random, new on every start)
```

The banner URLs, the QR code and `-o` carry the route. Every other path is a 404, the same one a path outside `--path-prefix` gets, with nothing that points to the route.

- **How the route is made.** It is 128 bits from the operating system's random source, written as 32 hex digits. It is new on every start and never saved, so restarting serv ends the old link.
- **With `--path-prefix`.** The route goes under the prefix: with `--path-prefix /files` the files are at `/files/<route>/`, and `/files` and `/files/` are 404s. See [Behind a reverse proxy](#behind-a-reverse-proxy).
- **It is not a login.** The secret is part of the URL, so it ends up in browser history and bookmarks, in a proxy's request log (serv's own log writes the route as `***`), in the `Referer` header when a page links elsewhere, and with anyone the link is forwarded to. Over plain HTTP, anyone on the network can read it; use `--tls` or an HTTPS proxy. For anything that matters use `--auth`; the two work together. Write mode on the network still needs a login or `--unsafe-open-write`.
- **Things to know.** The [health check](#health-check) moves under the route. `--robots` has no effect, since `/robots.txt` ends up under the route (as with `--path-prefix`). A `-P` upstream gets the whole mount, route included, in `X-Forwarded-Prefix`. `--silent` is refused, because the banner is the only place the route is shown. With only Unix sockets the banner has no URL, so read the `Route:` line. `random-route = true` works in the config file, and the file never holds the route itself.

### WebDAV

`serv --webdav` mounts the folder at `http://host:port/dav/`, so `/dav/a.txt` is `<root>/a.txt`. Add the flag, then mount it from your OS or rclone:

| Client | Mount |
| ------ | ----- |
| macOS Finder | Go > Connect to Server (`Cmd-K`), then enter `http://host:port/dav/` |
| Windows | `net use Z: http://host:port/dav/` |
| rclone | `rclone lsf :webdav: --webdav-url http://host:port/dav/ --webdav-vendor other` |
| davfs2 (Linux) | `mount -t davfs http://host:port/dav/ /mnt/dav` |

- **Read-write for signed-in users who may write.** Everyone who can read can list and download. A signed-in user whose rules grant a write permission can also save files (`PUT`), make folders (`MKCOL`), delete, rename and move, copy (`COPY`) and lock. Each verb needs what its API twin needs (a lock on a whole folder needs a write permission in that folder itself): `upload` to save a new file, plus `delete` to replace one, `mkdir` for a folder, `delete`, `rename` at both ends of a move, and `read` on a source with `upload` or `mkdir` at the destination for a copy. A user with only `edit` can save text files. A `PUT` never creates missing folders, so clients make them first. Anonymous visitors never write over WebDAV, even with `--write` on localhost or a rule that gives `anyone` upload, and a user with no write permission sees the same read-only mount as before. The banner says which one you get.
- **Per-folder permissions.** `OPTIONS` tells each user which verbs work where, so a user who may write only in `drop` gets a read-only mount at `/dav/` and a read-write one at `/dav/drop/`. Mount that folder's URL.
- **Locks are in memory.** Finder and Office lock a file while it is open. serv keeps exclusive locks, up to an hour each, only until it restarts, and they stop other WebDAV writers: the browser and the API don't look at them. A lock belongs to the user who took it.
- **Copy limits.** `COPY` copies at most a million entries, never follows symlinks, skips what the caller can't read, and answers `207` with the entries that failed when only some did. `PROPPATCH` is accepted and ignored: serv stores no properties.
- **Tested on macOS Finder.** It mounts, lists and reads files. Saving, locking and copying are covered by serv's own tests but haven't been tried against Finder, and Windows Explorer, rclone and davfs2 writes are expected to work but haven't been tested either.
- **Windows and Basic auth.** Windows allows Basic auth over plain HTTP only after you set the DWORD `HKLM\SYSTEM\CurrentControlSet\Services\WebClient\Parameters\BasicAuthLevel` to `2` and restart the WebClient service.
- **Windows file size.** Windows refuses files over about 50 MB until you raise `FileSizeLimitInBytes` under the same registry key.
- **Finder's probes.** Finder asks for names like `.DS_Store` and `._*` that serv always answers with 404, so the request log gets noisy. They are never stored either: creating one is refused with 403, so a Finder copy of a file with extended attributes may complain about its `._*` sidecar.
- **Flag conflicts.** `--webdav` can't be combined with `-d false`, because PROPFIND is a folder listing.
- **A folder named `dav`.** While the flag is on, a `dav` folder in the root is shadowed at its regular URLs. The banner warns about it.

See [`docs/api.md`](docs/api.md#webdav) for the protocol details.

### Live reload

`--live-reload` watches the served folder, or the served file, and tells open pages about changes over Server-Sent Events. serv adds a small script to every HTML page it serves. When only `.css` files change, stylesheets reload in place. Any other change reloads the page. Changes are batched for 100 ms, so a build that writes many files causes one reload. Changes to names hidden by `--hide`, or to dotfiles with `--no-dotfiles`, cause no reload.

### Custom headers

`--header 'Name: value'` adds a header to every response. Repeat it for more:

```sh
serv --header 'X-Frame-Options: DENY' --header 'Referrer-Policy: no-referrer'
```

The headers go on every response serv sends: files, the file browser and its assets, the JSON API, WebDAV, and also errors (401, 403, 404, 405), redirects, `304 Not Modified` and responses from a `-P` upstream.

- **A custom header never replaces one the response already has.** The check is per response and per name: if the response already carries a header of that name (in any case), serv adds none of your values for that name. So serv's own security headers, its CORS headers and its `Cache-Control` can't be weakened by accident. Two cases come up often:
  - A custom `Content-Security-Policy` covers your files, but the file browser's own pages keep serv's policy.
  - Set `Cache-Control` with `-c`. A custom one only lands on responses where serv sends none. The JSON API (and its errors) always sends `Cache-Control: no-store`, so a custom one never makes a folder listing stale.
- **The same name twice sends both values**, as separate header lines in the order given, on every response where serv doesn't set that name. Use it for two `Content-Security-Policy` policies or two `Link` headers.
- **Format.** Split at the first `:`, so a value keeps its own colons and commas (`--header 'Cache-Control: no-cache, no-store'`). Spaces around the name and the value are trimmed. The name must be a valid HTTP header name. The value can't be empty and must be printable ASCII.
- **Some names are refused**: `Connection`, `Keep-Alive`, `Proxy-Connection`, `Proxy-Authenticate`, `Proxy-Authorization`, `TE`, `Trailer`, `Transfer-Encoding`, `Upgrade`, `Content-Length`, `Content-Encoding`, `Content-Range` and `Date`. The first nine describe one connection (serv says `describes one connection and can't be set`), and the rest say how the body is read or are written by the server for each response (`serv writes it for each response`), so no fixed value is right.
- **A bad header stops serv at startup**, with an error that names the flag (or the config key and file) and which value it is. `--header` can add a header but can't remove one, so `--header 'X-A:'` is an error too.
- **A `-P` upstream keeps its own headers.** A custom header with the same name as one the upstream sent is not added.
- **`Strict-Transport-Security`** only means something over HTTPS, so use it with `--tls` or behind a proxy that terminates TLS.
- **`SERV_HEADER`** takes one `Name: value` per line, because a value often holds commas. A `--header` on the command line replaces the whole variable, and the variable replaces the config file's `header` list. For more than a couple of headers, the config file is easier: `header = ["X-Frame-Options: DENY", "Referrer-Policy: no-referrer"]`.
- **Known limit.** A request that hyper rejects before it reaches serv (a request line it can't parse, headers that are too large) gets a plain error response without the custom headers.

### Health check

`GET /__serv/health` answers 200 `ok`. It is always on and has no flag. It needs no login, even with `--auth`, and it reveals nothing else. Only that exact path is open.

- With `--path-prefix /files` it is `/files/__serv/health`. With `--tls`, probe `https://` and tell the probe to accept a self-signed certificate.
- With `--random-route` the check is under the random route too, so a fixed probe URL can't reach it, and `/__serv/health` is a 404. Don't combine the flag with a health probe.
- Probes show up in the request log like any other request. `-s` turns the log off on the terminal, and `--log-format off` turns it off everywhere.
- **The official Docker image has this check built in.** It probes `/__serv/health` on `SERV_PORT`. A setup with `--path-prefix`, `--tls` or a port from a flag needs an override; see [Health check](docs/docker.md#health-check) in the Docker guide.
- **In an image of your own,** an image based on the official one (`FROM ghcr.io/codemonkey800/serv`) keeps the check. Any other image needs its own. Pin the port, because without `-p` serv moves to the next free port, and probe with `wget`, which busybox-based images have and minimal images often lack `curl`:

```dockerfile
CMD ["serv", "-p", "8080", "/data"]
HEALTHCHECK --interval=30s --timeout=3s CMD wget -q -T 2 -O /dev/null http://127.0.0.1:8080/__serv/health || exit 1
```

serv stops cleanly on SIGTERM, so the image needs no `STOPSIGNAL`.

### JSON API

The web UI talks to serv through a small JSON API under `/__serv/`. You can use it from scripts too. A folder URL requested with `Accept: application/json` also returns its listing. [`docs/api.md`](docs/api.md) documents every route, parameter, JSON shape and error code.

```sh
curl -H 'Accept: application/json' http://127.0.0.1:8080/
curl 'http://127.0.0.1:8080/__serv/api/search?q=invoice'
curl 'http://127.0.0.1:8080/__serv/download?path=/photos/&format=tar.gz' | tar xz
```

## Usage

### URLs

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
| `/dav/`             | The folder over WebDAV, read-write for users who may write, with `--webdav` |

When a path matches nothing, serv tries these in order: the `--spa` file, the `-P` proxy, a root `404.html`, and then its own 404 page. serv's own login isn't forwarded to the proxy; see [Logins](#logins).

With `--path-prefix /files`, every URL above lives under that prefix (`/files/a/photo.jpg`, `/files/dav/`) and anything outside it is a 404. See [Behind a reverse proxy](#behind-a-reverse-proxy).

### Serve one file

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

The banner shows `File:` with the path in place of `Root:`, and a `Viewer:` line with the viewer URL. `Local:`, `Network:` and the QR code stay the root URL, which is the file, so scanning the code downloads or opens it. The name in the URL is the last part of the path you typed, so a symlink is served under the link's name. Names are matched exactly, with the same case.

Everything else in the folder is a 404, whichever way it's asked for: raw paths, listings, search, folder downloads, thumbnails, metadata, subtitles, `?hash`, the `404.html` and `.gz` or `.br` siblings, and `/dav/`. A zip file still opens in its viewer, and you can browse its entries. If the file is replaced by a symlink while serv runs, it answers 404 too, so a swap can't lead out of the share. A link in a Markdown file that points at another file or folder opens a page saying serv shares only this file, with a link back to it.

| Flag | With a file |
| ---- | ----------- |
| `--write`, `--allow-upload`, `--allow-mkdir`, `--allow-rename`, `--allow-delete`, `--allow-edit`, with or without `=DIR` | serv refuses to start. An upload would add files to the folder, editing would change the one you share, and renaming, moving or deleting the file would end the share |
| `--anonymous=DIR`, an `[[access]]` rule for any folder but `/`, and a rule that grants a write operation | serv refuses to start. There is no folder to scope to, and writes are refused already. A bare `--anonymous` works |
| `--webdav` | serv refuses to start, because a WebDAV mount is a folder |
| `--spa` | serv refuses to start, because there is no other file to fall back to |
| `-d`, `-i` | No effect. There are no listings or folders |
| `-g`, `-b` | The `.gz` and `.br` siblings are never used, because they are other files. Compression on the fly still applies |
| `--no-dotfiles`, `--hide` | serv refuses to start if they would hide the file's name (a dotfile with `--no-dotfiles`, or a name a `--hide` pattern matches). Otherwise no effect, since there is nothing else to hide |
| `--follow-external-symlinks` | No effect. You named the file, so it is served even when it is a symlink |
| `-a unix:<path>` | Works as usual. With only Unix sockets the banner shows `File:` and `Socket:`, and no `Viewer:` line, since there is no URL to build it from |
| `-e`, `-P`, `--live-reload`, `--path-prefix`, `--random-route`, `--auth`, `-S` | Work as usual. `--live-reload` watches only that file, `-e` maps `/page` to `page.html`, and with `--path-prefix /files` the file is at `/files/` and `/files/report.pdf` |

### More examples

```sh
serv -a 127.0.0.1 -p 3000 dist                        # loopback only, port 3000
serv -a 127.0.0.1 -a ::1 dist                         # loopback only, IPv4 and IPv6
serv -a unix:/run/serv/serv.sock dist                 # a Unix socket, for a reverse proxy
serv -P http://localhost:5000 .                       # proxy anything that isn't a file
serv --write --username me --password secret ~/share  # write mode on the LAN, with auth
serv -S -C cert.pem -K key.pem .                      # HTTPS
serv --header 'X-Frame-Options: DENY' dist            # add a header to every response
serv --log-format json --log-file access.log dist     # JSON request log in a file
```

Set `SERV_PASSWORD` instead of `--password`, `SERV_AUTH` instead of `--auth`, or put the logins in a file with `--auth-file`, to keep the password out of the process list. Each of them can hold a `sha256:` or `sha512:` [hash](#logins) instead of the password.

### Flags

<details>
<summary><b>Full flag reference</b></summary>

A flag with an optional value takes it only after `=`, as in `--spa=app.html`. That way `serv --spa dist` serves `dist`.

| Flag | What it does | Variable |
| --------------------------------- | ------------ | -------- |
| `[path]`                          | Folder or file to serve. A file is served alone, at `/` and at its name. Default `./public` if it exists, else `.` | `SERV_PATH` |
| `-p`, `--port <PORT>`             | Port. `0` picks a free one | `SERV_PORT` |
| `-a`, `--address <ADDR>`          | Address to bind. Repeat it, or separate addresses with commas, to listen on several. `unix:<path>` listens on a [Unix socket](#over-a-unix-socket) (not on Windows). Default `0.0.0.0` and `::`, every interface over IPv4 and IPv6 | `SERV_ADDRESS` |
| `-d <BOOL>`                       | Show folder listings. Default `true` | `SERV_SHOW_DIR` |
| `-i <BOOL>`                       | Serve `index.html` for folders. Default `true` | `SERV_INDEX` |
| `-g`, `--gzip`                    | Serve a `.gz` sibling when the client accepts gzip | `SERV_GZIP` |
| `-b`, `--brotli`                  | Serve a `.br` sibling when the client accepts brotli | `SERV_BROTLI` |
| `--no-compress`                   | Turn off on-the-fly brotli and gzip compression | `SERV_NO_COMPRESS` |
| `-e`, `--ext <EXT>`               | Extension tried for extension-less paths. Default `html` | `SERV_EXT` |
| `-s`, `--silent`                  | No banner and no request log on the terminal. A `--log-file` is still written | `SERV_SILENT` |
| `--cors[=HEADERS]`                | Enable CORS, optionally with extra allowed headers | `SERV_CORS` |
| `--header <NAME: VALUE>`          | Add a header to every response, like `--header 'X-Frame-Options: DENY'`. Repeat it for more. It never replaces a header serv sets | `SERV_HEADER` |
| `-o[=PATH]`                       | Open the browser after starting | `SERV_OPEN` |
| `-c <SECS>`                       | Cache-Control max-age. `-1` sends `no-store`. Unset sends `no-cache` with an ETag | `SERV_CACHE` |
| `-U`, `--utc`                     | Log dates in UTC | `SERV_UTC` |
| `--log-ip`                        | Log the client IP address in the default format. The other formats log it wherever they name `$remote_addr` | `SERV_LOG_IP` |
| `--log-format <FORMAT>`           | Request log format: `default`, `common`, `combined`, `json`, `off`, or a template like `'$remote_addr $uri $status'`. An empty value is `off`. See [logging](docs/logging.md) | `SERV_LOG_FORMAT` |
| `--log-file <FILE>`               | Write the request log to this file instead of the terminal. Append only, no colour, no rotation. See [logging](docs/logging.md) | `SERV_LOG_FILE` |
| `-P`, `--proxy <URL>`             | Proxy requests that resolve to nothing | `SERV_PROXY` |
| `--spa[=FILE]`                    | Serve this root file, default `index.html`, for unknown extension-less HTML requests | `SERV_SPA` |
| `--auth <USER:PASS>`              | Add a basic auth user. `PASS` can be a `sha256:` or `sha512:` hash. Repeat it for more users | `SERV_AUTH` |
| `--auth-file <FILE>`              | Add basic auth users from a file, one `USER:PASS` per line | `SERV_AUTH_FILE` |
| `--username <USER>`               | Basic auth user | `SERV_USERNAME` |
| `--password <PASS>`               | Basic auth password, or its `sha256:` or `sha512:` hash | `SERV_PASSWORD` |
| `--hash-password[=SCHEME]`        | Print the hash of a password, and exit. Asked for without echo on a terminal, else read from stdin (not hidden, one line). `SCHEME` is `sha256` (default) or `sha512` |  |
| `-S`, `--tls`, `--ssl`            | Serve HTTPS | `SERV_TLS` |
| `-C`, `--cert <FILE>`             | TLS certificate. Default `cert.pem` | `SERV_CERT` |
| `-K`, `--key <FILE>`              | TLS private key. Default `key.pem` | `SERV_KEY` |
| `-r`, `--robots[=TXT]`            | Serve `/robots.txt`, optionally with custom content | `SERV_ROBOTS` |
| `--no-dotfiles`                   | Hide and refuse dotfiles | `SERV_NO_DOTFILES` |
| `--hide <GLOBS>`                  | Hide and refuse names matching these patterns, like `*.log,node_modules`. Repeat it, or separate patterns with commas | `SERV_HIDE` |
| `--mimetypes <FILE>`              | Extra MIME mappings in Apache `.types` format | `SERV_MIMETYPES` |
| `--live-reload`                   | Reload open pages when files change | `SERV_LIVE_RELOAD` |
| `--write`                         | Write mode: all of upload, new folder, rename, move, delete, edit | `SERV_WRITE` |
| `--allow-upload[=DIR]`            | Allow uploading new files, everywhere or only under `DIR`. Replacing one also needs `--allow-delete` | `SERV_ALLOW_UPLOAD` |
| `--allow-mkdir[=DIR]`             | Allow new folders, including the ones an upload creates, everywhere or only under `DIR` | `SERV_ALLOW_MKDIR` |
| `--allow-rename[=DIR]`            | Allow renaming and moving files and folders, everywhere or only under `DIR` (a move needs it in both folders) | `SERV_ALLOW_RENAME` |
| `--allow-delete[=DIR]`            | Allow deleting files and folders, everywhere or only under `DIR` | `SERV_ALLOW_DELETE` |
| `--allow-edit[=DIR]`              | Allow editing text files and creating new ones in the browser, everywhere or only under `DIR`. Text only, up to 1 MiB | `SERV_ALLOW_EDIT` |
| `--anonymous[=DIR]`               | Let visitors who aren't signed in read, everywhere or only under `DIR`. Needs at least one user | `SERV_ANONYMOUS` |
| `--webdav`                        | Serve the folder over WebDAV at `/dav/`, read-write for users who may write | `SERV_WEBDAV` |
| `--path-prefix <PREFIX>`          | Serve everything under this URL prefix, like `/files` | `SERV_PATH_PREFIX` |
| `--random-route`                  | Serve everything under a [random URL path](#random-route) that is new on every start | `SERV_RANDOM_ROUTE` |
| `--unsafe-open-write`             | Allow `--write` or any `--allow-*` flag on a non-loopback address without auth | `SERV_UNSAFE_OPEN_WRITE` |
| `--max-upload <SIZE>`             | Upload size limit, like `500M` or `2G`. Default unlimited | `SERV_MAX_UPLOAD` |
| `--upload-mode <OCTAL>`           | File mode for uploaded files, like `644`. Unix only. Default: the umask decides | `SERV_UPLOAD_MODE` |
| `--upload-expiry <DURATION>`      | How long an unfinished upload is kept for resuming, like `30m`, `24h` or `7d`. Default `24h` | `SERV_UPLOAD_EXPIRY` |
| `--follow-external-symlinks`      | Serve symlinks that point outside the root | `SERV_FOLLOW_EXTERNAL_SYMLINKS` |
| `--cache-dir <DIR>`               | Thumbnail cache. Default the OS cache folder plus `/serv` | `SERV_CACHE_DIR` |
| `--no-thumbs`                     | Turn off thumbnails | `SERV_NO_THUMBS` |
| `--no-readme`                     | Don't show a folder's README below its listing | `SERV_NO_README` |
| `--title <TEXT>`                  | Label for the share, shown as the page title, in the browser's header and in the banner | `SERV_TITLE` |
| `--sort <KEY>`                    | Order the file browser starts in: `name` (default), `size`, `date` or `kind` | `SERV_SORT` |
| `--order <ORDER>`                 | Direction of that order: `asc` or `desc`. Default: `asc` for `name` and `kind`, `desc` for `size` and `date` | `SERV_ORDER` |
| `--no-qr`                         | Don't print a QR code in the banner | `SERV_NO_QR` |
| `--config <FILE>`                 | Load settings from a [config file](#config-file) | `SERV_CONFIG` |
| `--completions <SHELL>`           | Print a [completion script](#shell-completions-and-man-page) and exit. `SHELL` is `bash`, `zsh`, `fish`, `elvish` or `powershell` |  |
| `--manpage`                       | Print the [man page](#shell-completions-and-man-page) (roff) and exit |  |
| `-v`, `--version`                 | Print the version |  |
| `-h`, `--help`                    | Print help |  |

`::` is IPv6 only on every OS, so to get both families list both, as the default does. On a host without IPv6 the default runs on IPv4 alone. An address you list yourself that can't bind is an error. The default `::` can be reachable from outside your network if the machine has a global IPv6 address and no inbound firewall; `-a 0.0.0.0` gives IPv4 only.

#### Environment variables

Every flag except `-v`, `-h`, `--hash-password`, `--completions` and `--manpage` also reads a variable. The name is `SERV_` plus the flag name in capitals, with `-` as `_`. `--follow-external-symlinks` is `SERV_FOLLOW_EXTERNAL_SYMLINKS`. A short-only flag uses its field name, as the table shows.

| Kind | Variable value | Example |
| ---- | -------------- | ------- |
| Value flag | The value, as written after the flag | `SERV_PORT=3000` |
| Switch | A boolean. `true` turns it on, `false` is the same as unset | `SERV_WRITE=1` |
| `-d` and `-i` | A boolean | `SERV_SHOW_DIR=false` |
| Optional value | A boolean, or the value. `true` is the bare flag | `SERV_SPA=true`, `SERV_SPA=app.html`, `SERV_ALLOW_UPLOAD=inbox` |
| `--auth` | One `USER:PASS` per line | `SERV_AUTH=$'alice:pw1\nbob:pw2'` |
| `--header` | One `Name: value` per line | `SERV_HEADER=$'X-Frame-Options: DENY\nReferrer-Policy: no-referrer'` |
| `--address`, `--hide` | Comma-separated | `SERV_ADDRESS=127.0.0.1,::1`, `SERV_HIDE='*.log,node_modules'` |

- **Booleans.** `true`, `false`, `1`, `0`, `yes`, `no`, `on`, `off`, `y`, `n`, `t` and `f`, in any case. Anything else stops serv with an error. For an `--allow-*` switch, a value like `yes` or `1` is the boolean, so a folder with such a name is written `./yes`; serv stops at startup if the folder exists and the plain word was used.
- **Empty is unset.** `SERV_PORT=` is the same as no variable at all, so `SERV_LOG_FORMAT=off` is how the environment turns the request log off. The one exception is `SERV_USERNAME`, `SERV_PASSWORD`, `SERV_AUTH` and `SERV_AUTH_FILE`: when one is set but empty (and its flag isn't given), serv stops with an error instead of starting without auth. Unset it or give it a value.
- **Precedence.** A flag beats its variable, a variable beats the [config file](#config-file), and the file beats the default. The exception is a switch: one turned on by its variable can't be turned off from the command line, because `--write=false` is rejected. Unset the variable instead. Optional-value flags (which now include the five `--allow-*` switches and `--anonymous`), `-d` and `-i` can be turned off with `=false`, so `--allow-upload=false` turns off a variable's `SERV_ALLOW_UPLOAD=inbox`.
- **Kubernetes and Docker links.** `SERV_PORT` collides with the variables Kubernetes and Docker links inject for a service. A Service named `serv` sets `SERV_PORT=tcp://10.0.0.1:80`, which isn't a port. Name the Service something other than `serv`, or set `enableServiceLinks: false` on the pod. The [Kubernetes section](docs/docker.md#kubernetes) of the Docker guide has a complete Deployment.
- **Optional values and `=`.** The boolean rule holds on the command line too, so `--spa=true` is the same as a bare `--spa`.
- **Help.** `serv --help` lists the variable of every flag as `[env: SERV_…]`. It never prints their values.

```sh
SERV_PORT=3000 SERV_WRITE=1 SERV_USERNAME=me SERV_PASSWORD=secret SERV_PATH=~/share serv        # a one-liner
```

Under systemd, set the variables in a drop-in for the `serv@.service` unit that the Linux packages ship. [`docs/systemd.md`](docs/systemd.md) covers that, plus keeping passwords out of the unit and loading a config file.

#### Config file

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
password = "sha256:93915a0a4bf8f634cb1856494dd4304472ad46b9827f541f76b6761c49cc55b0"
```

The key is the flag's name without the dashes in front, so `--no-dotfiles` is `no-dotfiles`. As with variables, a short-only flag uses its field name, as the flag table shows: `show-dir`, `index`, `open` and `cache`. The folder is `path`. There is no key for `--config`, `-v`, `-h`, `--hash-password`, `--completions` or `--manpage`.

| Kind | TOML value | Example |
| ---- | ---------- | ------- |
| Switch, `show-dir`, `index` | A boolean | `write = true` |
| `port`, `cache` | An integer | `port = 3000` |
| Optional value (`cors`, `open`, `spa`, `robots`, `allow-upload`, `allow-mkdir`, `allow-rename`, `allow-delete`, `allow-edit`, `anonymous`) | A boolean, or a string. `true` is the bare flag | `spa = "app.html"`, `allow-upload = "inbox"` |
| `max-upload` | An integer (bytes), or a string | `max-upload = "500M"` |
| Everything else | A string | `path-prefix = "/files"` |
| `address`, `hide` | A string, or a list of strings | `address = ["127.0.0.1", "::1"]`, `hide = ["*.log", "node_modules"]` |
| `auth` | A list of strings | `auth = ["alice:pw1"]` |
| `header` | A list of strings | `header = ["X-Frame-Options: DENY"]` |

- **Precedence.** A flag beats its variable, a variable beats the file, and the file beats the default. A switch the file turns on can be turned off with its variable (`SERV_WRITE=false`), but not from the command line.
- **Only `--config` or `SERV_CONFIG` loads a file.** serv never looks for `serv.toml` on its own.
- **Relative paths** in the file (`path`, `cert`, `key`, `mimetypes`, `cache-dir`, `auth-file`, `log-file`) are relative to the file's folder, not to where you start serv. `~` isn't expanded. The folder in `allow-upload = "inbox"` and its four siblings is the exception: it is relative to the served folder, as `--allow-upload=inbox` is.
- **Mistakes stop serv.** An unknown key, a wrong type or a syntax error is an error with the file, line and column. It never prints the line itself or a password.
- **`upload-mode` is a string.** Write `upload-mode = "644"`. A bare number is refused, because TOML reads it as decimal.
- **`upload-expiry` is a string.** Write `upload-expiry = "12h"`. A bare number is refused.
- **Put top-level keys before the first `[[user]]` or `[[access]]`.** TOML reads a key after either header as part of that table, so serv refuses it.
- **Passwords can be hashes.** A `password` or `auth` value can be a `sha256:` or `sha512:` [hash](#logins), as `bob` is above. Hashed or not, treat the file as a secret: keep it out of version control and out of the served folder. serv refuses to start when a file with `[[user]]`, `auth` or `password` is inside the folder it serves, even if a flag overrides those keys. Move the file out, give the passwords with `SERV_AUTH`, or move them to an `auth-file` outside the folder. A file without passwords can sit in the folder, but it is served like any other file, so `/serv.toml` is downloadable.
- **Access rules** go in `[[access]]` tables: a `path` and an `allow` table of grants, such as `allow = { anyone = "read", alice = "all" }`. `path` is relative to the served folder, like the `DIR` in `--allow-upload=DIR`. They only work in a config file, and the flags `--allow-*=DIR` and `--anonymous=DIR` can't be combined with them. See [Permissions](#permissions).

</details>

### Shell completions and man page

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

### Behind a reverse proxy

`--path-prefix` lets serv live at a subpath, such as `https://example.com/files/`. Bind serv to loopback and let the proxy handle TLS:

```sh
serv -a 127.0.0.1 --path-prefix /files ~/share
```

serv serves everything under `/files/` and answers 404 to any other path. That covers files, the web UI and its assets, the JSON API, `--webdav`, live reload, thumbnails, search, archives, redirects and the banner URLs. `files`, `/files` and `/files/` all mean the same prefix, and nested prefixes like `/a/b` work. Each segment may use only letters, digits, `-`, `.`, `_` and `~`. Matching is byte-exact and case-sensitive, so a request that percent-encodes part of the prefix (`/%7Efiles/`) is a 404. A bare `/files` redirects to `/files/`.

**Don't strip the prefix at the proxy.** serv expects to receive `/files/a.txt` and removes `/files` itself. That is also why serv works the same with or without the proxy in front.

**nginx:**

```nginx
location /files/ {
    proxy_pass http://127.0.0.1:8080;   # no path after the port, so the prefix is kept
    proxy_set_header Host $http_host;   # serv sees the host the browser used
    proxy_http_version 1.1;
    proxy_buffering off;                # live reload and streamed zip downloads
    proxy_request_buffering off;        # uploads stream through
    client_max_body_size 0;             # or match --max-upload
}
```

**Caddy:**

```caddyfile
example.com {
    redir /files /files/
    reverse_proxy /files/* 127.0.0.1:8080
}
```

Don't use `handle_path /files/*` in Caddy, or `proxy_pass http://127.0.0.1:8080/;` in nginx. Both strip the prefix, and every link and redirect will point at the wrong place.

Running serv in Docker? The Docker guide has [Compose examples for Traefik and Caddy](docs/docker.md#behind-a-reverse-proxy), at the root of a host and under `/files`.

Things to know:

- **WebDAV moves.** With `--webdav` the mount is at `https://example.com/files/dav/`.
- **Write mode needs the `Host` header and auth.** serv checks the `Host` header of every write, `curl -T` included. Pass the original one on (`$http_host` in nginx; Caddy already does). Behind a proxy the host is a domain name, not an IP or `localhost`, so write mode also needs a login: `--auth`, or `--username` and `--password`.
- **Your own pages need relative links.** serv doesn't rewrite HTML it serves. A page with `<link href="/style.css">` asks for `/style.css` outside the prefix. Use `style.css` or `../style.css`.
- **`robots.txt` is at `/files/robots.txt`.** Crawlers only read the host's root, so set the site's `robots.txt` at the proxy. `-r` isn't useful here.
- **`-P` proxy fallback.** The upstream sees the path inside the prefix (`/api/x`, not `/files/api/x`) plus an `X-Forwarded-Prefix: /files` header, and any `X-Forwarded-Prefix` the client sent is dropped. serv doesn't rewrite the upstream's responses, so a redirect like `Location: /login` points outside the prefix. The upstream has to honour `X-Forwarded-Prefix` or redirect with relative URLs.
- **Paths in the JSON API don't change.** They stay root-relative. Only URLs that serv writes, like redirects, WebDAV hrefs and the live reload script, carry the prefix. See [`docs/api.md`](docs/api.md).

#### Over a Unix socket

To keep serv off the network entirely, listen on a Unix socket and point the proxy at it:

```sh
serv -a unix:/run/serv/serv.sock --path-prefix /files ~/share
```

**nginx:**

```nginx
location /files/ {
    proxy_pass http://unix:/run/serv/serv.sock;   # no URI after the socket, so the prefix is kept
    proxy_set_header Host $http_host;
}
```

Use the other `location` settings from the nginx example above as they are.

**Caddy:**

```caddyfile
example.com {
    redir /files /files/
    reverse_proxy /files/* unix//run/serv/serv.sock
}
```

Check it from the shell:

```sh
curl --unix-socket /run/serv/serv.sock http://localhost/__serv/health
```

Rules for sockets:

- **Mode `0660`.** Only the socket's owner and group can connect. Run the proxy as that user, or put its user in that group. It also needs search permission (`x`) on the socket's parent folder.
- **serv doesn't create the parent folder.** A missing folder is an error.
- **Leftovers are replaced.** A socket left by an earlier run is removed at startup. A socket that a running server holds, or a path that is any other kind of file (a regular file, a folder, a symlink), is an error, and serv touches nothing.
- **Cleanup.** serv removes the socket on Ctrl-C and on `SIGTERM`. After a `SIGKILL` the file stays, and the next start removes it as stale.
- **Banner.** It shows one `Socket:` line per socket.
- **Only sockets means no port.** `-p` is ignored, there is no QR code, and `-o` is skipped with a warning, because a browser can't open a socket. With IP addresses beside the socket, those work as usual.
- **No `--tls`.** serv refuses `--tls` with a socket. Let the proxy terminate TLS.
- **No client IP.** Requests over the socket have no client address, so `--log-ip` logs none and `-P` adds nothing to `X-Forwarded-For`. The proxy sets `X-Forwarded-For` itself.
- **Use an absolute path.** A relative path resolves against the working directory, also when it comes from the config file.
- **Commas.** `-a` and `SERV_ADDRESS` split on commas, so a path with a comma needs the config file's `address` list.
- **Path length.** The OS limits a socket path to about 100 bytes.
- **Beside IP addresses.** A socket can share a server with IP addresses: `-a 127.0.0.1 -a unix:/run/serv/serv.sock`.
- **Not supported.** Abstract sockets (`@name`) and systemd socket activation.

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
| `Shift+P`              | New paste, in write mode |
| `Shift+F`              | New file, in write mode |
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
| `E`        | Edit the file, in the code, text and Markdown viewers, with `--allow-edit` |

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

**Editor**: `mod+S` saves, `Tab` inserts a tab, and `Esc` leaves the field. These work while typing.

**CSV**: `Esc` in the filter box clears it.

</details>

## Security and limits

serv is built for your own machine and your local network. Keep these in mind before you share it more widely:

- **It listens on every interface by default.** The default addresses are `0.0.0.0` and `::`, every interface over IPv4 and IPv6, so anyone on your network can browse the folder. A machine with a global IPv6 address and no inbound IPv6 firewall may also be reachable from the internet. `-a 0.0.0.0` gives IPv4 only; `-a 127.0.0.1` keeps it local.
- **It isn't hardened for the public internet.** If you expose it, put it behind a reverse proxy with TLS and turn on basic auth. To serve it at a subpath, see [Behind a reverse proxy](#behind-a-reverse-proxy).
- **Logins have the same rights unless you set rules.** By default every login can do what any other can. [`[[access]]` rules](#permissions) give each user, or `anyone`, their own rights per folder.
- **Rules cover serv, not the disk.** They decide who may do what through serv. Hard links, and the targets of symlinks that `--follow-external-symlinks` lets out of the root, are not checked.
- **A password given as a flag is visible in the process list.** `--auth` and `--password` show up in `ps` for anyone on the machine. Prefer `SERV_AUTH`, `SERV_PASSWORD` or `--auth-file` where you can, or give a [hash](#logins) instead of the password.
- **A hash keeps the password out of sight, not out of reach.** With `sha256:` or `sha512:` in place of a password, the password itself never lands in `ps`, the shell history or a config file, and the hash can't be used to sign in. But the hash is unsalted and fast, so someone who gets it can guess a short or common password from it offline. Use a long random password. Basic auth over plain HTTP still sends the password itself.
- **Write mode can delete files for good.** There is no trash or undo. See [Write mode](#write-mode) for the safety checks.
- **Basic auth over plain HTTP is clear text.** The password travels unencrypted, which matters most when you mount WebDAV over a network you don't trust. Use `--tls` or a [TLS reverse proxy](#behind-a-reverse-proxy) there.
- **It never transcodes.** Media plays only if your browser can decode it.

Found a security problem? Please report it privately through [GitHub's security advisories](https://github.com/codemonkey800/serv/security/advisories/new) rather than in a public issue.

## Contributing

Contributions are welcome, from bug reports to new viewers. [`CONTRIBUTING.md`](CONTRIBUTING.md) covers building, testing and project conventions, and [`docs/architecture.md`](docs/architecture.md) explains how serv works inside.

## License

serv is released under the [MIT License](LICENSE).
