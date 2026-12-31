# File browser

Folders open in a browser with list and grid views. This page covers the listing, selecting several entries, the menu on files and folders, the README panel, the flags that shape the browser, plain listings for clients without JavaScript, `--hide`, and search.

![serv's file browser in list view with the dark theme, with the folder's README below the listing](images/browser-list-dark.png)

## The listing

- **Views.** List and grid. Grid view shows thumbnails for images, and, when `ffmpeg` is on your `PATH`, for videos and for audio files with embedded cover art. An audio file without cover art keeps its icon. `--no-thumbs` turns thumbnails off, and `--cache-dir` sets where they are cached.
- **Path.** The path at the top stays on one line and always shows the current folder. When it doesn't fit, the folders nearest the root fold into a `…` that lists them as links.
- **Sort and filter.** Sort by name, size, date or kind, filter by kind, and show hidden files.
- **Folder downloads.** Download any folder as a zip, a tar or a gzipped tar. The same menu copies a ready-to-run `curl` or `wget` command for the folder, written for POSIX shells (sh, bash, zsh and fish), with a `USER` placeholder when logins are on, so the password is asked for and never lands in your shell history. See [The `wget` command](#the-wget-command).
- **Big folders.** Rows are virtualized, so folders with tens of thousands of entries scroll smoothly. A folder with more than 100,000 entries isn't listed: the browser shows the server's error instead (`the folder has more than 100000 entries`). It can't be downloaded as a zip or tar either, and a folder download stops partway if a folder inside it is that big. Its files are still served by URL.
- **Symlinks.** A symlink shows a link icon, and the list and grid also show where it points, as a path relative to the served folder. Paths outside the served folder are never shown. With [several folders](configuration.md#serve-several-folders), `/` lists them, read-only, and paths start with a folder's name.

## Selecting

A click selects one entry. To act on several at once, select them in either view:

| Input | Does |
| --- | --- |
| `mod`+click | Adds an entry to the selection, or removes it |
| `Shift`+click | Selects the range from the last clicked entry |
| Checkbox on a row or tile | The same as `mod`+click. It shows on hover, and on every entry once you've picked one |
| Checkbox in the list header | Selects every entry shown, or clears them when all are selected |
| Long press, on touch | Picks the entry and opens its [menu](#the-menu). From then on a tap adds or removes entries instead of opening them. A held finger never drags |
| `Space`, `mod+A`, `Shift`+arrows, `Esc` | See [Keyboard shortcuts](keyboard-shortcuts.md#browser) |

`mod` is Ctrl, or Cmd on a Mac. Because `mod`+click and `Shift`+click select, they don't open a name in a new tab or window. Middle-click does, and so does **Open in new tab** in the [menu](#the-menu).

The selection belongs to one folder and is cleared when you leave it. An entry that the kind filter or the hidden-files toggle hides, or that a refresh no longer lists, drops out of it. A plain click, or moving with the keyboard, goes back to one entry.

### The selection bar

With two or more entries selected, a bar takes the place of the kind filter. It shows the count and total size, such as `12 selected · 3.4 GB`, a button for each action you're allowed, and a button that clears the selection.

![Four photos selected in grid view with the dark theme, in write mode: each has a blue outline and a ticked checkbox, and the bar above them reads 4 selected, 1.2 MB, with Download, Copy command, Move to…, Delete and a clear button](images/selection-bar.jpg)

The size adds up the files and asks serv for each folder's size. A `≥` in front means the total is at least that: a folder's size is still loading, couldn't be read or was cut short. With more than 50 folders selected, none is measured, and the `≥` total counts the files only.

- **Download** gets the selection as one zip, tar or gzipped tar. The archive has the folder's name and layout, and holds the selected entries only. It leaves out what a [folder download](api.md#notes-per-route) would.
- **Save to Photos**, on an iPhone or iPad, hands the selected photos and videos to the share sheet. See [Save to Photos](#save-to-photos).
- **Copy command** copies a `curl` or `wget` command for the selection.
- **Move to…** and **Delete** are [write mode](write-mode.md#several-at-once)'s.

Download, Save to Photos and Copy command need no write flag, only permission to read the folder.

The copied `curl` command sends the names in a form, split over several `-d` options when there are many. The system still limits the length of a whole command (about 2 MiB on Linux and 1 MiB on macOS), so tens of thousands of names don't fit:

```sh
curl -fL -o 'photos.zip' -d 'path=/photos/&name=a.jpg&name=2025' 'http://127.0.0.1:8080/__serv/download'
```

The `wget` one fetches the selected files by their URLs, without recursion, so the links in an HTML or CSS file aren't followed. Selected folders are mirrored with the folder's [`wget` command](#the-wget-command), one URL each, with the same limits. With both selected, the line holds the two commands, and with logins on each asks for the password:

```sh
wget -N -P 'photos' 'http://127.0.0.1:8080/photos/a.jpg' ; wget -r -l inf -np -nH --cut-dirs=1 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' -P 'photos' 'http://127.0.0.1:8080/photos/2025/?raw'
```

Behind a reverse proxy, pass the original `Host` header on: without it, serv refuses the **Download** of a selection too long for a URL, which the browser sends as a form. A form can't carry a name with a line break, so for such a name in a long selection the browser shows an error instead: select fewer entries, or use **Copy command**.

### Right-click

Right-clicking one of several selected entries opens a menu of the selection bar's actions for all of them. Right-clicking any other entry selects it alone and opens [its own menu](#the-menu). The `⋯` button, `Shift+F10`, the Menu key and a long press on touch follow the same rule.

## The menu

Every file and folder has one menu with what you can do with it, in read-only shares too.

![A file's menu in list view with the dark theme, opened on main.rs in write mode: Open, Open in new tab, Open raw file and Edit; Download, Copy download command, Copy link, Copy path, Share…, Checksum and Details; Rename, Move to…, Copy to… and Duplicate; and Delete in red, with keyboard shortcuts beside the items that have one](images/context-menu.png)

| Input | Opens |
| --- | --- |
| Right-click on a row or tile | The entry's menu |
| `⋯` button on a row or tile | The same menu. It shows on hover, on focus and on a selected entry, and always on a touch screen |
| `Shift+F10`, or the Menu key | The menu of the selected entry, next to its row or tile |
| Long press, on touch | The entry's menu |
| Right-click or long press on a [search](#search) result | The result's menu |
| Right-click on the empty part of the listing | The [folder menu](#the-folder-menu) |

These actions need only permission to read:

| Action | On | Does |
| --- | --- | --- |
| **Open** | Files and folders | Opens the file in its viewer, or the folder |
| **Open in new tab** | Files and folders | The same, in a new tab |
| **Open raw file** | Files | Opens the file's own URL in a new tab |
| **Download** | Files | Saves the file |
| **Save to Photos** | Photos and videos, on an iPhone or iPad | Hands the file to the share sheet. See [Save to Photos](#save-to-photos) |
| **Download as…** | Folders | Downloads the folder as a zip, a tar or a gzipped tar |
| **Copy download command** | Files and folders | Copies a command. For a file it is one `curl` line that saves the file under its name. For a folder you pick a [`curl` or `wget` command](#the-wget-command). With logins on, it has a `USER` placeholder |
| **Copy link** | Files and folders | Copies the full URL: the viewer's page for a file, the listing for a folder |
| **Copy path** | Files and folders | Copies the path below the served folder, such as `/photos/a b.jpg`, not URL-encoded. A folder's path ends in `/` |
| **Share…** | Files and folders | Shows the link and its QR code |
| **Checksum** | Files | Shows the file's SHA-256, to copy |
| **Details** | Files and folders | Shows the name, path, type, size and time of the last change. Adds a folder's total size and file count, a symlink's target, and the dimensions of an image or video and a video's duration (videos need `ffmpeg`) |

[Write mode](write-mode.md) adds **Edit**, **Upload here…**, **Rename**, **Move to…**, **Copy to…**, **Duplicate** and **Delete**.

A menu lists only what applies to the entry and what you're allowed to do. On a touch screen, or in a window 640 px wide or less, it is a sheet from the bottom edge. To move around it with the keyboard, see [Menus](keyboard-shortcuts.md#menus).

`Shift`+right-click opens the browser's own menu instead, with items such as "Save link as". A rename field and the README panel always have the browser's menu.

### Save to Photos

On an iPhone, **Download** puts a photo or video in Files, not in the photo gallery. **Save to Photos** hands the file to the share sheet, where **Save Image** or **Save Video** puts it straight into Photos. **Download** works as before, on every device.

It's in the menu of a file or search result, in the [selection bar](#the-selection-bar), and in a [viewer](viewers.md)'s header (on a phone, in its `⋯` menu). It shows only when all of these are true:

- The device is an iPhone or iPad. Desktop browsers don't show it, and neither does Chrome on Android, which can turn a share down only after every file has loaded.
- The page is secure, which in practice means HTTPS: `--tls`, or a [reverse proxy](reverse-proxy.md) that serves HTTPS. Over plain HTTP from another device there is no such action.
- The browser can share files, and says it can share this type.
- The file is a `.jpg`, `.jpeg`, `.png`, `.gif`, `.webp`, `.heic`, `.heif`, `.mp4` or `.mov`.

The file is loaded into the browser before it is shared. When that takes more than a moment, a dialog shows the progress, with a **Cancel** button. If loading took too long for your first tap to still count, the dialog then says **Ready to save**: tap **Save to Photos** once more to open the share sheet. Closing the share sheet without picking anything also leaves you at **Ready to save**, so you can open it again. If a file doesn't load, you can try again or download it instead. Saving from a viewer pauses a playing video.

One save takes up to 50 files and 200 MB in all, because every file is held in memory at once. Above that, the dialog offers **Download instead**, the normal download.

A selection can hold folders and other kinds of file. **Save to Photos** shows when at least one selected entry qualifies, and leaves the rest out. The dialog says how many while the files load, so a quick save goes to the share sheet without saying. **Download instead** gets the whole selection, as the bar's **Download** does.

serv doesn't transcode, so your iPhone or iPad may refuse a video whose codec it can't play, even in an `.mp4` or `.mov`.

### The folder menu

A right-click on the empty part of the listing, or `Shift+F10` with nothing selected, acts on the folder you're in:

- **New folder**, **New file**, **New paste** and **Upload**, in [write mode](write-mode.md), where you're allowed.
- **Download as…**, **Copy download command**, **Copy link** and **Details** for the folder.
- **Refresh** reads the folder again.
- **Select all** picks every entry shown.

## README panel

A folder's README (`README.md`, `README.markdown`, `README.mdx`, `README.txt` or `README`) shows below the listing. Markdown is rendered and sanitized like the [Markdown viewer](viewers.md), relative links and images resolve against the folder, and the panel collapses (serv remembers the choice). Use `--no-readme` to turn it off.

## Title

`--title 'Family photos'` labels the share. The text replaces `serv` as the page title and in the header of folder pages and of a single shared file, the banner prints it as a `Title:` line, and the plain listing (`?raw`) puts it before `Index of /path`. It is a label only, so download names and the WebDAV name stay the folder's name.

serv stops with an error on an empty title, one with nothing visible (like only zero-width characters), or one with a line break, another control character or a text-direction control. An empty `SERV_TITLE` is ignored, like every [variable](configuration.md#environment-variables).

## Default sort

`--sort date` opens every folder newest first. The values are `name` (the default), `size`, `date` and `kind`. `--order asc` or `--order desc` sets the direction. Without `--order`, `name` and `kind` run ascending and `size` and `date` run descending (largest and newest first), as when you pick that column in the browser. `--order` alone applies to `name`.

This is only the starting order. Any change in the sort menu (the column, the direction or the "Folders first" toggle) sets that visitor's order from then on. Their browser keeps it, every page on that origin shares it, and it wins over the flags. The plain listings (`?raw` and `?simple`) use the same order. Folders always stay first.

## Plain listings

Clients without JavaScript get a plain listing. curl, lynx and `wget -r` work out of the box.

- **`?raw`** on a folder URL gives a server-rendered page with ordinary links that lynx, w3m and `wget -r` can walk. A symlink's row ends in ` -> /target`, or ` (link)` when there is no target to show.
- **`?simple`** gives the names alone, one per line.

Both follow the same rules as the browser: logins, `--no-dotfiles`, `--hide`, symlinks and `-d false`.

```sh
lynx 'http://127.0.0.1:8080/?raw'
wget -r -l inf -np -nH --cut-dirs=1 -e robots=off -R 'index.html?raw*' --accept-regex '^[^?]*[^/?]$|/[?]raw(&hidden=1)?$' -P 'photos' 'http://127.0.0.1:8080/photos/?raw'
curl 'http://127.0.0.1:8080/photos/?simple'
```

<p align="center">
  <img src="images/plain-listing.png" alt="lynx showing serv's plain listing of a Documents folder, with file names, sizes and modified times" width="600">
</p>

### The `wget` command

The `wget` line above is what the **Copy command** menu item produces.

- `-l inf` lifts wget's default depth limit of 5.
- `-e robots=off` keeps it going when you run serv with `--robots`.
- `-nH --cut-dirs=1 -P 'photos'` puts the mirror in one `photos` folder instead of `127.0.0.1:8080/photos/`. Raise `--cut-dirs` by one for each segment of a `--path-prefix`.
- `--accept-regex` keeps wget to real files and the folders' `?raw` listings, so a link like `style.css?v=2` in an HTML file doesn't save a junk copy.

The command is written for POSIX shells (sh, bash, zsh and fish) and GNU Wget 1.x. Its limits:

- wget2 mirrors nothing when the folder's path needs percent-encoding, such as a space.
- Wget 1.x turns `%25XX` back into `%XX`, so it fails or skips a file whose name holds a literal `%` followed by two hex digits (such as `100%25.txt`). The `curl` archive items copy those names correctly.
- With `--live-reload` on, wget's copies of `.html` files carry the script serv injects, while the `curl` archives hold the original bytes.

## Hiding names

`--hide` keeps names out of sight. A name that matches is left out of listings, search, folder sizes and zip and tar downloads, and gives 404 when someone asks for it.

```sh
serv --hide '*.key,node_modules' ~/project
```

- **One name, any depth.** Each pattern is matched against one file or folder name, never a path, so `--hide node_modules` covers every `node_modules` folder in the tree.
- **Syntax.** Patterns use `*`, `?` and `[...]`. Commas separate patterns, so a pattern can't contain one. A pattern with a `/` or braces stops serv with an error.
- **Case.** Case is ignored, so `*.key` also hides `SERVER.KEY`. Case folding follows Unicode, so `ärger*` also hides `Ärger.txt`.
- **Bytes, not characters.** `?` and `[...]` count one byte, so `?` doesn't match a single non-ASCII character, and `caf[éè].txt` won't match `café.txt`.
- **Symlinks.** As with `--no-dotfiles`, a symlink with a visible name that points into a hidden folder still works, and only its target is withheld from listings.
- **Always hidden.** serv hides its own upload temp files (`.serv-upload-*.part`) and [trash folder](write-mode.md#trash) (`.serv-trash`) whatever the flags say.

## Search

Press `/` or `Cmd+K` anywhere to open fuzzy search. Search the current folder or everything under the root. `Enter` opens the result, and `Cmd+Enter` shows it in its folder. The index is built on the server the first time you search, and it rebuilds in the background once it goes stale. The other keys are in [Keyboard shortcuts](keyboard-shortcuts.md#search).

A result has the same [menu](#the-menu): right-click it, long press it on touch, or press `Shift+F10` or the Menu key for the highlighted one. It adds **Show in folder**, the same as `mod+Enter`. Picking an action closes search.

The actions that change things appear only for a result in the folder you're browsing, and **Upload here…** is not offered on a result. With a file open in the viewer, **Rename**, **Move to…**, **Copy to…**, **Duplicate** and **Delete** close it and go to the folder first. For a result anywhere else, use **Show in folder**.

![Search palette filtering "mand" by size and date, with a chip for each filter and the size and age of each result](images/search.png)

**Filters.** Type a size or date filter in the search box, alone or next to a name.

| Type | To find |
| --- | --- |
| `size:>100mb` | Files over 100 MB |
| `size:<=1.5gb` | Files of 1.5 GB or less |
| `size:0` | Empty files |
| `newer:7d` | Files and folders modified in the last 7 days |
| `older:1y` | Files and folders not modified for a year (365 days) |
| `report size:>1mb newer:30d` | Names matching `report`, over 1 MB and modified in the last 30 days |

Size units are `b`, `kb`, `mb`, `gb` and `tb`, and sizes are 1024-based, as the browser shows them. Date units are `m` (minutes), `h`, `d`, `w` and `y`. A filter has no spaces inside; anything that isn't a valid filter is searched for as part of the name. A size filter finds files, not folders. With no name, the first filter sets the order: largest, smallest, newest or oldest first. The palette's footer shows the filters serv understood, and each result shows its size and date (on a narrow screen they are left out). Sizes and dates are as of the last index build, so a file you just changed can match its old values for a moment. The [API](api.md#notes-per-route) has the full syntax.

Scripts can search through the [JSON API](api.md): `curl 'http://127.0.0.1:8080/__serv/api/search?q=invoice'`.
