# File browser

Folders open in a browser with list and grid views. This page covers the listing, the README panel, the flags that shape the browser, plain listings for clients without JavaScript, `--hide`, and search.

![serv's file browser in list view with the dark theme, with the folder's README below the listing](images/browser-list-dark.png)

## The listing

- **Views.** List and grid. Grid view shows thumbnails for images, and, when `ffmpeg` is on your `PATH`, for videos and for audio files with embedded cover art. An audio file without cover art keeps its icon. `--no-thumbs` turns thumbnails off, and `--cache-dir` sets where they are cached.
- **Path.** The path at the top stays on one line and always shows the current folder. When it doesn't fit, the folders nearest the root fold into a `…` that lists them as links.
- **Sort and filter.** Sort by name, size, date or kind, filter by kind, and show hidden files.
- **Folder downloads.** Download any folder as a zip, a tar or a gzipped tar. The same menu copies a ready-to-run `curl` or `wget` command for the folder, written for POSIX shells (sh, bash, zsh and fish), with a `USER` placeholder when logins are on, so the password is asked for and never lands in your shell history. See [The `wget` command](#the-wget-command).
- **Big folders.** Rows are virtualized, so folders with tens of thousands of entries scroll smoothly. A folder with more than 100,000 entries isn't listed: the browser shows the server's error instead (`the folder has more than 100000 entries`). It can't be downloaded as a zip or tar either, and a folder download stops partway if a folder inside it is that big. Its files are still served by URL.
- **Symlinks.** A symlink shows a link icon, and the list and grid also show where it points, as a path relative to the served folder. Paths outside the served folder are never shown.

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
