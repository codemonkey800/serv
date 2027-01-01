<p align="center">
  <img src="web/public/favicon.svg" width="96" height="96" alt="serv logo">
</p>

<h1 align="center">serv</h1>

<p align="center">
  <b>A file server you can look at. One binary turns any folder into a web app you can browse, search and manage.</b>
</p>

<p align="center">
  <a href="https://github.com/codemonkey800/serv/actions/workflows/ci.yml"><img src="https://github.com/codemonkey800/serv/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/codemonkey800/serv/releases/latest"><img src="https://img.shields.io/github/v/release/codemonkey800/serv" alt="Latest release"></a>
  <a href="https://crates.io/crates/serv-cli"><img src="https://img.shields.io/crates/v/serv-cli" alt="crates.io"></a>
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Linux%20%7C%20Windows-blue" alt="Platforms: macOS, Linux, Windows">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/codemonkey800/serv" alt="MIT license"></a>
</p>

<p align="center">
  <a href="https://codemonkey800.github.io/serv/">Website</a> ·
  <a href="#features">Features</a> ·
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#why-serv">Why serv</a> ·
  <a href="#documentation">Docs</a> ·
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

Point serv at a folder, several folders or a single file, and you get a file browser, viewers for most file types, fuzzy search and, when you allow it, uploads and editing. Use it to share a folder with your phone, collect files in a drop box, preview a project, or put a share behind a reverse proxy with logins. The web UI is compiled into the binary, so there is nothing else to install. Every path still serves the raw file, so serv also works anywhere a plain static server does.

## Features

### Browse

List and grid views with thumbnails, sorting, the folder's README underneath, and folder downloads as zip, tar or tar.gz. [Select several entries](docs/file-browser.md#selecting) to download them as one archive, or, in write mode, to move or delete them together. Every file and folder has a [menu](docs/file-browser.md#the-menu), on right-click and on its `⋯` button. curl, lynx and `wget -r` get plain listings. [More on the file browser](docs/file-browser.md).

```sh
serv --title 'Family photos' --sort date ~/Pictures
```

![serv's file browser in list view with the dark theme, with the folder's README below the listing](docs/images/browser-list-dark.png)

### View

Click a file, or add `?view` to its URL, to open it in a viewer. The arrow keys step through the folder. [All formats](docs/viewers.md).

| | |
| --- | --- |
| ![Image viewer showing EXIF details](docs/images/viewer-image.jpg) | ![Video player with subtitles](docs/images/viewer-video.jpg) |
| **Images.** Zoom, rotate, EXIF details and a slideshow. | **Video.** Plays the folder as a playlist, with repeat and shuffle. Subtitles from nearby `.vtt` and `.srt` files, playback speed, picture in picture and resume. |
| ![Markdown viewer rendering a Mermaid diagram](docs/images/viewer-markdown.png) | ![Code viewer with Rust syntax highlighting](docs/images/viewer-code.png) |
| **Markdown.** Sanitized rendering with Mermaid diagrams, footnotes and task lists. | **Code.** Syntax highlighting for dozens of languages, with line wrap and copy. |
| ![CSV viewer filtering 2,500 rows](docs/images/viewer-csv.png) | ![PDF viewer showing a report](docs/images/viewer-pdf.png) |
| **CSV and TSV.** A virtualized table with a filter box. | **PDF.** Rendered with pdf.js, with find, outline, zoom and a dark-mode invert. |
| ![JSON viewer showing a collapsible tree](docs/images/viewer-json.png) | ![Audio player with a playlist of the folder](docs/images/viewer-audio.png) |
| **JSON.** A collapsible tree with a raw view. | **Audio.** Plays the whole folder as a playlist, with repeat and shuffle. |

Fonts, zip archives and HTML have viewers too.

### Search

Press `/` to fuzzy-search the folder you're in, or everything under the root. Add filters such as `size:>100mb` or `newer:7d` to [narrow by size and date](docs/file-browser.md#search). [Search keys](docs/keyboard-shortcuts.md#search).

![Search palette filtering "mand" by size and date, with a chip for each filter and the size and age of each result](docs/images/search.png)

### Manage and edit

`--write` turns the browser into a file manager: upload, make folders, rename, move, copy, duplicate, delete, and edit text files in place. [More on write mode](docs/write-mode.md).

```sh
serv --auth me:pw --write ~/notes
```

<picture>
  <source type="image/webp" srcset="docs/images/edit.webp">
  <img src="docs/images/edit.png" alt="Edit in place: server.rs is open in the code viewer, and a click on Edit turns it into an editor that keeps the syntax highlighting and line numbers. The view zooms in on the /healthz route, where a double-click selects &quot;ok&quot;, &quot;healthy&quot; is typed over it and &quot;unsaved changes&quot; appears. ⌘S saves: the note clears, Save greys out and a Saved toast appears. The file then changes on disk, and the next edit and ⌘S show a red bar, &quot;This file changed elsewhere since you opened it&quot;, with Reload, Overwrite and Keep editing. A click on Overwrite saves anyway.">
</picture>

### Resumable uploads

A big upload carries on from where it stopped after a dropped connection, and after a page reload when you pick the same file again. Scripts can do the same with `PATCH`. [How it works](docs/write-mode.md#resumable-uploads).

<picture>
  <source type="image/webp" srcset="docs/images/resume.webp">
  <img src="docs/images/resume.png" alt="Demo: Upload sends launch-video.mp4 into the docs folder. Partway through, the connection drops and the queue row shows 1.6 MB of 3.4 MB, Resuming… with a grey bar. The connection comes back, the bar turns blue and carries on from the same point, the row says Done and the file appears in the list">
</picture>

### Upload from your phone

Scan the QR code in the banner, then upload files or take a photo straight into the folder. [Phone uploads](docs/phone-uploads.md). Over HTTPS, [Save to Photos](docs/file-browser.md#save-to-photos) goes the other way, handing photos and videos to the share sheet of an iPhone or iPad.

```sh
serv --write --auth you:pw ~/Pictures
```

<picture>
  <source type="image/webp" srcset="docs/images/phone.webp">
  <img src="docs/images/phone.jpg" alt="Demo: serv --write --auth you:pw ~/Pictures prints a URL and QR code, then a phone opens the folder as a grid, taps Upload and Take photo, the upload queue fills, and image.jpg appears first in the grid">
</picture>

### Also included

- Mount the folder over [WebDAV](docs/webdav.md) in Finder, Windows, rclone or davfs2, read-write with locks.
- Give each person a folder, or let anyone look while only signed-in users change things, with [per-folder permissions](docs/auth.md#permissions).
- Already sign people in at a reverse proxy? `--auth-header` [takes their name from it](docs/auth.md#sign-in-through-a-reverse-proxy), so the permissions need no second password.
- Keep deleted files for a while with [`--trash`](docs/write-mode.md#trash), 30 days by default (not on Windows).
- Share a link nobody can guess with a [random route](docs/configuration.md#random-route).
- [Share one file](docs/configuration.md#serve-one-file) with `serv report.pdf`, and nothing else in its folder.
- [Serve several folders](docs/configuration.md#serve-several-folders) at once with `serv ~/Pictures ~/Videos`, each under its own name.
- Reload open pages when files change with [live reload](docs/configuration.md#live-reload).
- Serve a single-page app with `--spa`, and send unknown paths to another server with `-P` ([fallback order](docs/configuration.md#urls)).
- Keep names like `*.key` or `node_modules` out of sight with [`--hide`](docs/file-browser.md#hiding-names).
- Serve HTTPS with `--tls`, or run under a subpath or on a Unix socket [behind a reverse proxy](docs/reverse-proxy.md).
- Add [custom headers](docs/configuration.md#custom-headers) to every response.
- Range requests, ETags, gzip and brotli compression, CORS, and IPv4 and IPv6 out of the box.
- Run the official [Docker image](docs/docker.md) or the hardened [systemd unit](docs/systemd.md) from the Linux packages, and probe the [health check](docs/configuration.md#health-check).
- Keep settings in a [config file](docs/configuration.md#config-file) or `SERV_*` environment variables.
- Write [request logs](docs/logging.md) as JSON or your own format, to a file.
- Script it with the [JSON API](docs/api.md).
- Install [shell completions and a man page](docs/configuration.md#shell-completions-and-man-page).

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

Homebrew and the Linux packages (`.deb`, `.rpm` and AUR) also install shell completions and the man page. For other installs, see [Shell completions and man page](docs/configuration.md#shell-completions-and-man-page).

</details>

`ffmpeg` is optional. When it's on your `PATH`, serv adds video thumbnails, audio cover art thumbnails and video metadata.

## Quick start

```sh
serv                                    # serve ./public if it exists, else the current folder, on :8080
serv ~/Pictures                         # serve a folder
serv ~/Pictures ~/Videos                # serve several folders, at /Pictures/ and /Videos/
serv report.pdf                         # share one file, and nothing else in its folder
serv -a 127.0.0.1 --write ~/inbox       # accept uploads, loopback only
serv --auth alice:pw1 --auth bob:pw2 ~/share   # two logins
```

<p align="center">
  <img src="docs/images/terminal.png" alt="serv's startup banner with local and network URLs and a QR code" width="600">
</p>

The banner prints a URL for every address serv listens on, and a QR code for your phone. More examples, every flag, the environment variables and the config file are in [Configuration](docs/configuration.md).

## Why serv

There are plenty of good file servers. serv is for when you want to *look at* what you're serving, and manage it, not just list it.

| | serv | [miniserve](https://github.com/svenstaro/miniserve) | [dufs](https://github.com/sigoden/dufs) |
| --- | --- | --- | --- |
| Grid view with thumbnails | ✅ Images, video and audio cover art | — | — |
| In-browser viewers | ✅ 12 kinds | README only | Plain-text editor |
| Search | Fuzzy, recursive, with size and date filters | Name filter, one folder | Recursive name match |
| Upload, rename, move, delete | ✅ | Upload, new folder, delete | ✅ |
| Edit text files in the browser | ✅ With a conflict check | — | ✅ |
| Resume an interrupted upload | ✅ Automatic in the browser, or `PATCH` | — | ✅ `PATCH` append |
| WebDAV | ✅ Read-write, with locks | Read-only | ✅ |
| Live reload | ✅ | — | — |
| Hide names by pattern | Hidden and refused | — | Hidden, still downloadable |
| QR code for your phone | ✅ | ✅ | — |

The [full comparison](docs/comparison.md) has 25 rows. Need only a quick listing with nothing to install? `python -m http.server` is already on most machines. Comparison checked against miniserve 0.35.0, dufs 0.47.0 and Python 3.15, in December 2026.

## Documentation

The guides are also on the site, at <https://codemonkey800.github.io/serv/docs/>.

| Topic | Covers |
| --- | --- |
| [File browser](docs/file-browser.md) | Views, sorting, the README panel, `--title`, plain listings, `--hide`, search |
| [Viewers](docs/viewers.md) | Every supported format and browser codec limits |
| [Write mode](docs/write-mode.md) | `--write`, the `--allow-*` switches, editing, uploads from scripts, resumable uploads, `--trash`, safety checks |
| [Phone uploads](docs/phone-uploads.md) | The QR code, **Take photo**, **Record video**, what happens when a name is taken |
| [Logins and permissions](docs/auth.md) | `--auth`, `--auth-file`, `--auth-header`, Argon2id password hashes, failed sign-in limits, `--anonymous`, `[[access]]` rules |
| [WebDAV](docs/webdav.md) | Mounting the folder, who can write, locks, client notes |
| [Configuration](docs/configuration.md) | Every flag, environment variables, the config file, URLs, several folders, single-file mode, random route, headers, health check |
| [Behind a reverse proxy](docs/reverse-proxy.md) | `--path-prefix`, `--allowed-hosts`, nginx and Caddy, upload limits, sign-in at the proxy with `--auth-header`, writes without a serv login, Unix sockets |
| [Keyboard shortcuts](docs/keyboard-shortcuts.md) | Browser, search, viewers and editor |
| [Request log](docs/logging.md) | Formats, templates, JSON, log files |
| [Docker](docs/docker.md) and [systemd](docs/systemd.md) | Running serv as a service |
| [JSON API](docs/api.md) | Every route, field and error code |
| [Architecture](docs/architecture.md) and [access control design](docs/access-control.md) | How serv works inside |

## Security and limits

serv is built for your own machine and your local network. Keep these in mind before you share it more widely:

- It listens on every interface by default, over IPv4 and IPv6, so anyone on your network can browse the folder. `-a 127.0.0.1` keeps it local. See [Ports and addresses](docs/configuration.md#ports-and-addresses).
- It isn't hardened for the public internet. To expose it, put it [behind a reverse proxy](docs/reverse-proxy.md) with TLS, turn on logins (serv's own, or [the proxy's](docs/reverse-proxy.md#let-the-proxy-sign-people-in)) and list its public hostname with [`--allowed-hosts`](docs/configuration.md#allowed-hosts).
- Basic auth over plain HTTP sends the password in clear text, so serv warns at startup when a login has a password and it listens beyond loopback without TLS. A password given as a flag shows up in `ps`. See [Keeping passwords safe](docs/auth.md#keeping-passwords-safe).
- Every login has the same rights until you write [per-folder rules](docs/auth.md#permissions), and rules cover what happens through serv, not hard links or the rest of the disk.
- Writable shares sandbox raw HTML, SVG and other active pages by default. Use `--trusted-static-site` only when you trust every writer to run scripts on the site's origin. See [Trusted static sites](docs/configuration.md#trusted-static-sites).
- Delete is permanent, with no undo, unless [`--trash`](docs/write-mode.md#trash) is on. See the write-mode [safety checks](docs/write-mode.md#safety-checks).

Found a security problem? Please report it privately through [GitHub's security advisories](https://github.com/codemonkey800/serv/security/advisories/new) rather than in a public issue.

## Contributing

Contributions are welcome, from bug reports to new viewers. [`CONTRIBUTING.md`](CONTRIBUTING.md) covers building, testing and project conventions, and [`docs/architecture.md`](docs/architecture.md) explains how serv works inside.

## License

serv is released under the [MIT License](LICENSE). The licences of the icons and some libraries in the web UI are in [third-party notices](web/public/third-party-notices.txt).
