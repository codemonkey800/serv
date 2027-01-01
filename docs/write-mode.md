# Write mode

`--write` turns the browser into a simple file manager. You can drag and drop files or pick them to upload, create folders, rename, move, copy, and delete. **Rename**, **Move to…**, **Copy to…**, **Duplicate** and **Delete** are in each entry's [menu](file-browser.md#the-menu), on right-click and on its `⋯` button. To move something, you can also drag a row onto a folder. **Upload here…** in a folder's menu picks files and uploads them into that folder without opening it. You can also delete or move [several at once](#several-at-once). Uploads show live progress, speed and time left, and you can cancel them.

```sh
serv -a 127.0.0.1 --write --max-upload 500M ~/inbox
```

![Write mode with New folder, New file, New paste and Upload in the header, and an upload queue with one file done and three in progress](images/write-upload.png)

On a network address, write mode needs a login. See [Safety checks](#safety-checks).

> [!WARNING]
> Delete is permanent, with no undo, unless [`--trash`](#trash) is on. The browser asks before every delete, once for [a whole selection](#several-at-once).

On Unix, recursive delete, including WebDAV `DELETE` on a folder, refuses the whole folder with `409 Conflict` if it contains entries hidden by `--no-dotfiles` or `--hide`, upload temporary files, or names that cannot be addressed as UTF-8. It also refuses trees with more than 1,000,000 entries or entries more than 256 levels below the folder. The inspection leaves the tree intact on refusal and checks symlinks by their own names without following their targets. A concurrent change during removal can stop the delete partway with `409 Conflict`. Entries already removed stay deleted, and hidden entries and upload temporary files are never removed by recursive delete. The removal walk holds each folder open, so swapping a folder for a symlink mid-delete can’t redirect it. Before each folder is removed, serv checks that its name in the parent still holds the folder it just emptied. If another folder or a link was put there meanwhile, the delete stops with `409 Conflict` and leaves it alone. Unix can't remove a folder through a descriptor, so a gap of a few instructions is left between that check and the removal. In it, a local process could put a different, empty folder at the same name in the same parent, and that folder would be removed. A folder with entries or a link there is refused instead. Requests to serv can't do this to each other.

On Windows and other non-Unix platforms, serv can't hold the folders open for safe removal. A recursive folder delete returns `409 Conflict` even if the folder is empty. This includes WebDAV `DELETE` on a folder and WebDAV `COPY` that would replace a folder. The API can delete an empty folder with `recursive: false`.

## Contents

- [Choosing what's allowed](#choosing-whats-allowed)
- [Limiting a switch to one folder](#limiting-a-switch-to-one-folder)
- [Several at once](#several-at-once)
- [Copy and duplicate](#copy-and-duplicate)
- [Uploads from a phone](#uploads-from-a-phone)
- [New paste](#new-paste)
- [Editing in the browser](#editing-in-the-browser)
- [Upload from a script](#upload-from-a-script)
- [Resumable uploads](#resumable-uploads)
- [Storage limits](#storage-limits)
- [Trash](#trash)
- [Several folders](#several-folders)
- [Safety checks](#safety-checks)

## Choosing what's allowed

To allow only some of what `--write` does, use `--allow-upload`, `--allow-mkdir`, `--allow-rename`, `--allow-delete` and `--allow-edit` instead. `--write` is all five. For an upload-only drop box:

```sh
serv -a 127.0.0.1 --allow-upload ~/inbox
```

Anonymous resumable uploads require an `Upload-Token` of at least 16 characters on every
`PATCH`, `HEAD` and `DELETE`. The browser generates a random token for each upload and
keeps it for retries and for [continuing after a reload](#resumable-uploads). See the [resumable upload API](api.md#resumable-uploads) for the allowed characters.

The browser hides the actions that aren't allowed, and the server refuses them with 403. Some actions need two switches:

| Action | Needs |
| --- | --- |
| Upload a new file | `--allow-upload` |
| Upload into folders that don't exist yet | `--allow-upload` and `--allow-mkdir` |
| Replace an existing file with an upload | `--allow-upload` and `--allow-delete` |
| Keep both files when a name is taken | `--allow-upload` |
| Rename or move within one rule | `--allow-rename` at both ends |
| Move across rules | `read` and `delete` at the source, `upload` at the destination, and `mkdir` there for a folder. |
| Edit a text file, or make a new one | `--allow-edit` |
| Copy a file to another folder | `read` at the source, `--allow-upload` at the destination |
| Copy a folder to another folder | `read` at the source, `--allow-mkdir` at the destination, and `--allow-upload` for the files in it |
| Duplicate | The same as a copy, with the entry's own folder as the destination |

The move request guard accepts `rename` in any rule, or both `delete` and `upload`, which can come from different rules.

Every [safety check](#safety-checks) applies to each switch. To give each user different rights, see [Logins and permissions](auth.md#permissions).

## Limiting a switch to one folder

Give a switch a folder with `=`: `--allow-upload=inbox` lets callers upload under `/inbox` and nowhere else. The rest of the share stays read-only, and a write outside the folder gets 403 `forbidden`, with a message like `upload is not allowed in /`. Switches can differ by folder:

```sh
serv -a 127.0.0.1 --allow-upload --allow-delete=trash ~/share   # upload anywhere, delete only under /trash
```

- **Relative to the served folder.** An absolute path is not read from the disk's root. With [several folders](#several-folders), it starts with one's name.
- **Write the `=`.** `--allow-upload inbox` serves `inbox` with uploads allowed everywhere. With two or more paths, serv [refuses](configuration.md#flags-before-a-path) a switch without `=` right before one.
- **The folder must exist** when serv starts, and neither it nor any folder on the way to it can be a symlink.
- **Pinned folders.** A folder named by a switch, and every folder above it, can't be renamed or deleted through serv by anyone, because that would change which folder the rule covers.
- **Symlinks.** A switch with a folder never lets a write through a symlink that leads out of the folder. Rename and delete of a symlink itself are judged by the folder that holds it.
- **`--write` has no folder form.**

The browser's menus go by the folder you're in. So **Upload here…** can be offered on a subfolder with its own [rule](auth.md#permissions), and then refused with 403: the upload's row shows the message, such as `upload is not allowed in /reports/`, and a notice names the file. It also works the other way: under `--allow-upload=inbox`, the menu of `inbox` in `/` has no **Upload here…**, so open the folder to upload there. **Copy to…** is offered in any folder you can read. Its picker turns **Copy here** off in a folder that doesn't allow the copy, and if serv refuses a copy anyway, the picker stays open with the message.

The rules for empty values, boolean words and two flags on one folder are in the [access control design](access-control.md#new-and-changed-flags).

## Several at once

[Select two or more entries](file-browser.md#selecting), then use the selection bar, the right-click menu or the keys. Each action shows only where you're allowed to take it.

- **Delete** (`Delete` or `mod+Backspace`) asks once, naming the count and the items, with their total size. It says whether they go to the [trash](#trash) or are deleted for good.
- **Move to…** (`Shift+M`) opens the same folder picker as for one entry. Selected folders can't be chosen as the destination, so nothing can be moved into itself. The picker says how many names are already taken there. Those entries aren't moved, and the report lists them.
- **Drag** any selected entry onto a folder to move the whole selection. The drag image shows the count, and a selected folder won't take the drop. Dragging an entry that isn't selected moves only that one. Dragging takes a mouse or a trackpad: on touch, holding an entry [selects it](file-browser.md#selecting), so use **Move to…**.
- **Rename**, **Copy to…** and **Duplicate** are for one entry at a time.

The `⋯` button and right-click on one of several selected entries show the actions for all of them. On any other entry, they select it alone and show its own menu.

The browser sends one request per entry, a few at a time, and refreshes the folder once at the end. With `--trash`, each deleted entry is its own item in the trash. A batch that takes more than a moment shows its progress, such as `Deleting 7 of 30…`, with a **Stop** button. Stop starts no more requests and lets the running ones finish.

A failure doesn't stop the rest. A name taken in the destination or a [pinned folder](#limiting-a-switch-to-one-folder) fails on its own, and the browser then reports `Moved 10 of 12` or `Deleted 10 of 12`, with each failed entry and why, and how many were not run after a stop. Those entries stay selected, so you can try them again.

## Copy and duplicate

**Copy to…** opens the folder picker of **Move to…**, with **Copy here** at the end. **Duplicate** makes a copy next to the original under a numbered name. Both are in the menu of a file or folder, not of a symlink or of several selected entries.

- **Nothing is replaced.** **Copy here** is off when the name is taken in the destination, and in the entry's own folder, where **Duplicate** is the way. A folder can't be copied into itself.
- **Numbered names.** A duplicated file is numbered as an upload is, such as `photo (1).jpg`. A folder gets the number at the end, such as `photos (1)`.
- **What is skipped.** Names hidden by `--hide` or `--no-dotfiles`, unfinished uploads, the trash, folders you can't read, broken links and links out of the served folder are left out without a word. Other dotfiles are copied, whether or not the browser shows them.
- **What fails.** Symlinks are never copied, so any other link inside a folder is reported as failed. A failure doesn't stop the rest: the browser then lists each entry that wasn't copied and why, and says when the copy stopped early.
- **Limits.** A folder can hold at most 1,000,000 entries and 64 GiB of files, or nothing is copied. `--max-upload` applies to each file, and `--upload-mode` sets its mode. A copy stops after 1,000 failures.
- **One request.** serv does the whole copy in one request. While **Copy to…** runs, only **Stop** ends its dialog. A **Duplicate** that takes more than a moment shows its progress, with a **Stop** button too. What was copied before a stop stays.
- **Behind a reverse proxy.** The proxy's read timeout can cut a long copy short and leave part of it, so raise it if you copy large folders.

Scripts can copy with `POST /__serv/api/fs/copy` ([the API's write routes](api.md#write-routes)).

## Uploads from a phone

On a phone or tablet, Upload also offers **Take photo** and **Record video**, which send a shot from the camera into the folder you're in. [Phone uploads](phone-uploads.md) covers the QR code, the login you need and what happens when a name is taken.

## New paste

**New paste** saves text as a file without making one first. Paste or type into the box, name it or let serv name it by the time, and it is saved as a `.txt` file in the folder you're in and opened in the viewer. It is in the header, in the Upload menu on a phone, and on `Shift+P`. It needs only `--allow-upload`, and it never replaces a file: a taken name gets a numbered copy.

## Editing in the browser

**Edit** changes a code, text or Markdown file in place. Open the file in the viewer and press `E` or the Edit button, and the viewer becomes an editor. `mod+S` saves, and Esc leaves the field. A code file keeps its syntax highlighting and line numbers while you edit, and follows the viewer's Wrap switch. Text and Markdown files are edited as plain text.

**New file** makes an empty or short text file with a name you choose. It is in the header, in the Upload menu on a phone, and on `Shift+F`.

Both need only `--allow-edit`, with no `--allow-upload`, `--allow-delete` or `--allow-mkdir`, and both go through `PUT /__serv/api/fs/edit` ([the API's write routes](api.md#write-routes)). The server enforces the limits below. They are not only hidden in the UI.

- **UTF-8 text of at most 1 MiB**, or `--max-upload` when that is smaller. A file over the limit, a binary file, one that isn't UTF-8 and a symlink stay read-only, and the viewer says why. `--allow-edit` is not a way to upload a photo or replace a big file.
- **No silent overwrite.** A save is checked against the version the editor loaded (`If-Match`). If the file changed meanwhile, the editor says so and offers **Reload** (drop your changes), **Overwrite** (save yours anyway) or **Keep editing**.
- **Mode kept.** A saved file keeps its permission bits, so a script stays executable. The owner becomes serv's user, as with an upload that replaces a file.
- **Line endings and BOM.** A file that is all CRLF is saved as CRLF, and a BOM stays. A file that mixes endings is saved as LF, and the editor warns first.
- **Unsaved changes are guarded.** Closing the viewer, stepping to another file and leaving the page ask you to save or discard first. The browser's Back button is not intercepted.
- **New file never replaces.** A taken name is refused with 409 `conflict`.
- **Which files.** Editing is for the code, text and Markdown viewers. JSON, CSV and HTML files have no Edit button. With `--gzip` or `--brotli`, a file that has a precompressed copy can't be edited, because that copy is what visitors get.

## Upload from a script

A `PUT` on a file's own path saves the body as that file, so plain `curl -T` works, with no header to add:

```sh
curl -u me -T notes.txt http://192.168.1.20:8080/inbox/notes.txt
curl -u me -T notes.txt http://192.168.1.20:8080/inbox/      # curl adds the file name
curl -u me -T notes.txt -H 'If-None-Match: *' http://192.168.1.20:8080/inbox/notes.txt   # never replace
```

It is the same upload as the browser's, so every rule above applies: it needs a login and `--allow-upload`, plus `--allow-delete` to replace a file and `--allow-mkdir` for folders that don't exist yet.

- **Answers.** A new file answers `201 Created` with a `Location` and an `ETag`, and a replaced one `204 No Content`.
- **Taken names.** `?onConflict=fail` or `?onConflict=rename` changes what happens when the name is taken.
- **Preconditions.** `If-Match`, `If-None-Match` (including `*`) and `If-Unmodified-Since` are honoured and fail with 412. With `--gzip` or `--brotli`, the `ETag` of a `GET` that got a precompressed sibling works in `If-Match` too.
- **When it's on.** Only when a user with a password is defined, some folder allows `upload`, there is no `-P`, and you serve a folder. There is no flag for it. Otherwise a `PUT` gets 405. The request has to send that password: a name from a [proxy's header](auth.md#sign-in-through-a-reverse-proxy) gets 401.
- **WebDAV.** With `--webdav`, `PUT /dav/...` is the [WebDAV](webdav.md) one instead, with its own rules.

Details are in the [`PUT` section of the API reference](api.md#put-on-a-files-own-path).

To read a file, edit it and save it back, mind `--live-reload`. It adds a script tag to the HTML that `GET` returns (and `?download` and `?raw` don't remove it), so a round trip would write the tag into your file. Fetch the original bytes from `/dav/<path>` with `--webdav` instead (`curl -u me http://192.168.1.20:8080/dav/inbox/page.html`), and save to the plain path.

## Resumable uploads

A large upload survives a flaky connection or a laptop that went to sleep. The browser does it by itself: when the connection drops, the row in the upload queue shows **Resuming…**, waits, asks serv how many bytes it already has and continues from there. Cancel, and Skip on a name conflict, free what was kept.

An upload also survives a reload, a closed tab or a browser restart. The browser can't keep the file itself, so pick or drop the same file into the same folder again. The row shows **Resuming…**, the bar starts where serv is, and only the rest is sent. This works until `--upload-expiry` has passed since the last bytes arrived. If serv no longer has the bytes, the upload starts from zero, with no error.

- **The same file** has the same name, size and last-modified time, goes into the same folder and comes from the same signed-in user (or an anonymous visitor again). In a dropped folder, the name includes the path inside it. The contents aren't compared: a file whose size or last-modified time changed is a new upload, but one that was changed without either is treated as the same file, so only the bytes serv doesn't have yet are sent.
- **What the browser keeps.** One small `localStorage` entry for each unfinished upload that has started, with its token and its file's details, never the contents. It is removed when the upload finishes, or when you cancel or skip it. Closing the upload panel over a failed upload removes it too. An expired entry is removed at your first upload after the page loads. The browser allows up to a minute past `--upload-expiry` (a quarter of it, when that is shorter), because its note of the last bytes can lag behind serv's.
- **Uploaded pages.** Writable shares sandbox raw HTML and SVG by default to keep those pages away from the file browser's saved upload entries. This covers anonymous resume tokens. [Trusted static-site mode](configuration.md#trusted-static-sites) is for origins where every writer is trusted to run scripts.
- **Failed uploads.** While the row is there, use **Retry**. After a reload, upload the file again. Picking the file again while the failed row is still listed continues it in a new row, and **Retry** on the old row then starts a separate upload from the beginning.
- **Name conflicts.** Overwrite or Keep both isn't remembered across a reload, so the browser asks again if the name is taken.
- **Stopped by the browser.** If the browser itself ends the request, and not your Cancel, the row shows **Canceled**. The upload is not forgotten: uploading the file again continues it. While that new upload is unfinished, **Retry** on the old row starts a separate one.
- **Private windows and blocked storage.** Closing a private window forgets its entries. With storage blocked or full, nothing is kept, and a reload starts the file again. Uploads work as usual otherwise.
- **Two tabs.** A file that you upload while another tab is uploading it shares that upload on serv. The file stays intact, but canceling in one tab makes the other start from zero.

The browser sends a file in pieces of 8 MiB, one request each, one after the other. A file of up to 8 MiB still goes in one request. So a reverse proxy that limits how long or how big one request may be only has to fit one piece, not the whole file. See [Uploads through a proxy](reverse-proxy.md#uploads-through-a-proxy).

From a script, send the file with `PATCH`, the position of the first byte in `Upload-Offset` and the file's whole size in `Upload-Length`. `HEAD` with `?upload` says how far serv got (curl needs `-I` for it):

```sh
size=$(stat -c %s big.iso)
tok="$(stat -c %s-%Y big.iso)"   # size and mtime: another version of the file gets another upload
off=$(curl -u me -sI -H "Upload-Token: $tok" 'http://192.168.1.20:8080/inbox/big.iso?upload' | awk 'tolower($1)=="upload-offset:"{print $2+0}')
tail -c +$((off + 1)) big.iso | curl -u me -X PATCH -T - \
  -H "Upload-Token: $tok" -H "Upload-Offset: $off" -H "Upload-Length: $size" http://192.168.1.20:8080/inbox/big.iso
```

Run the same two commands again after an interruption and it continues where it stopped.

- **Where the bytes wait.** serv holds the bytes that arrived in a hidden `.serv-upload-<id>.part` file in the target folder, which is never listed, served, searched or downloaded, and moves it into place when the last byte is there.
- **Same rules as an upload.** The permissions and the rules for a taken name are those of a normal upload.
- **When it's on.** A `PATCH` on a file's own path is on in the same cases as `curl -T` (a login with a password, `--allow-upload`, no `-P`), and needs the password. The browser's one also works for anonymous `--write`, and for a name from a proxy's header, on localhost or on a host listed in `--allowed-hosts`.
- **Capacity.** On Unix, partial uploads and displaced folders share 4,096 slots. On Windows, each has its own limit of 4,096 slots. When the applicable limit is reached, a resumable upload that needs a new slot gets HTTP 503 (`busy`) with `Retry-After: 1`. An upload that already has a slot can continue. A folder replacement that needs a new slot gets the same response when its limit is reached. On Windows, retained folders never expire (see **Expiry**). To make room when the folder limit is reached, remove hidden `.serv-upload-<id>.part` folders by hand and restart serv. At startup, serv skips over retained folders even when the folder limit is reached, so it can still find unfinished uploads. Uploads inside retained folders can't be resumed.
- **Expiry.** An upload nobody finishes is deleted after `--upload-expiry`, `24h` by default (`30m`, `12h`, `7d`; also `SERV_UPLOAD_EXPIRY` and `upload-expiry` in the config file). Each chunk starts the time again. On Unix, the sweeper also removes expired folders left behind by replacements. On Windows, serv leaves those folders in place because it can't safely verify their paths. They stay hidden and are never listed, served or downloaded. They take up disk space until removed by hand.
- **Request log.** Each piece is a request, so a large browser upload writes one log line per 8 MiB.

The wire format and the answer for every case are in the [resumable uploads section of the API reference](api.md#resumable-uploads).

## Storage limits

For a writable deployment, set a finite per-file limit such as `--max-upload 500M`
(`SERV_MAX_UPLOAD=500M` or `max-upload = "500M"` in TOML). Bound total usage with a
filesystem quota or a dedicated volume of fixed capacity. For example, mount a 20 GiB
filesystem at `/srv/serv-data` and give the serv account write access there:

```sh
serv -a 127.0.0.1 --write --max-upload 500M --upload-expiry 12h /srv/serv-data
```

The filesystem limit must cover current files, uploads in progress, unfinished hidden
`.serv-upload-*.part` files, and [.serv-trash](#trash) when enabled. Leave space for several
simultaneous uploads and for replacements, which hold an old file and a new temporary file
at the same time. The per-file limit and expiry periods place no bound on the total bytes
written. Monitor available space and account for retained upload parts and trash when
responding to a full volume. Put thumbnails and proxy buffers on separately bounded storage
if they share a host with writable data.

If you use a proxy, stream uploads and set a finite request limit that fits the [8 MiB
browser chunks and any one-shot clients](reverse-proxy.md#uploads-through-a-proxy).

## Trash

With `--trash`, a delete moves the file or folder into a hidden `.serv-trash` folder at the top of the served folder (with [several](#several-folders), of the one that held it), and serv removes it for good after `--trash-expiry`, `30d` by default.

```sh
serv -a 127.0.0.1 --write --trash --trash-expiry 7d ~/inbox
```

The expiry is written like `--upload-expiry` (`30m`, `12h`, `7d`), and `0` is refused. Both are also variables (`SERV_TRASH`, `SERV_TRASH_EXPIRY`) and config file keys (`trash`, `trash-expiry`). `--trash` allows nothing new: what a caller may delete stays the same.

- **What goes there.** A delete in the browser or through the API, and a WebDAV `DELETE`.
- **What doesn't.** A file or folder that is replaced, by an upload, an edit, or a WebDAV `PUT`, `MOVE` or `COPY`, is gone as before.
- **Same checks.** A delete is refused for the same reasons as without `--trash`, so a folder with hidden entries stays where it is. The move is a single rename, so it never stops partway.

### Layout

Each delete gets its own folder, named after the time of the delete (UTC) and a random part. Inside it, the entry is at the path it had in the served folder:

```
<served folder>/
  .serv-trash/
    20261222T101530Z-3f9a1c2b5d6e7f80/
      docs/reports/q3.pdf                  the deleted file, at its original path
    20261222T101544Z-0a1b2c3d4e5f6071/
      docs/reports/q3.pdf                  the same path deleted again, no clash
```

serv makes `.serv-trash` and these folders with mode `0700`, so other local users can't read what is in them. A `.serv-trash` folder that already exists keeps its mode.

### Restoring

There is no restore in the browser or the API. Move the entry back on disk, as the user serv runs as or as root:

```sh
cd ~/inbox
ls -d .serv-trash/*/docs/reports/q3.pdf   # every deleted copy, named by time
mv -i .serv-trash/20261222T101530Z-3f9a1c2b5d6e7f80/docs/reports/q3.pdf docs/reports/
```

Check that nothing is at the old path first, because `mv` puts a folder inside an existing one of the same name. If the folder above was deleted too, make it with `mkdir -p`. Don't copy a whole item folder over the served folder with `cp -a`: that also gives the served folder, and the folders in it, the permissions of the copies in the trash, including `0700`.

### Cleanup

- **When.** serv removes expired items at startup, then every quarter of the expiry (at least every 250 ms, at most every 60 s). This happens only while serv runs with `--trash`, whatever the write flags say.
- **Age.** It counts from the time in the item folder's name, not from any file's modification time.
- **Only its own.** serv removes only the item folders it made. Anything else you put in `.serv-trash` stays, and stays hidden. A symlink inside an item is removed, never followed.
- **Stuck items.** An item serv can't remove, such as one holding a folder without write permission, stays until its permissions are fixed or you remove it by hand. serv logs a warning for it, once for as long as it runs, and keeps trying.

### Hidden with or without the flag

`.serv-trash` is never listed, served, searched, downloaded or written to through serv, whether `--trash` is on or not. Without `--trash`, a trash left by an earlier run is neither filled nor cleaned, and deletes are permanent. Remove it by hand to empty it.

### Limits

- **Unix only.** On Windows and other non-Unix platforms serv refuses to start with `--trash`. It also refuses when you serve a single file.
- **No size cap.** Deleted data uses disk space until it expires.
- **One filesystem.** Deleting something on a different filesystem than `.serv-trash`, such as inside a mount or a btrfs subvolume within the served folder, gives 409 (`this is on a different filesystem than the trash folder, so it can't be deleted while --trash is on`). serv never copies it or deletes it for good instead. On an overlayfs, such as a container's own filesystem, a folder that comes from a lower layer can give the same 409, because it can't be renamed in one step.
- **Mount points.** A folder that is itself a mount point, or is in use, gives 409 (`this is in use or is a mount point, so it can't be moved to the trash`).
- **Mounts deeper inside.** A folder that holds another filesystem further down, such as a mount or a btrfs subvolume, gives 409 (`this folder holds another filesystem, such as a mount, so it can't be deleted while --trash is on`) and nothing moves. An expired item that holds one, say after something was mounted inside the trash, is left whole and tried again later. serv tells filesystems apart by device number, so it can't detect a bind mount of the same filesystem: deleting a folder that holds one moves the mount into the trash too, and the files in it are deleted when the item expires. Unmount it first. A single file that is itself a mount point isn't checked either: it can be moved to the trash with its folder, where serv can't remove it, so it and the folders above it stay until it is unmounted.
- **Depth.** Deleting from a folder more than 128 levels below the served folder gives 409 (`this is nested too deeply to move to the trash`).
- **Something else at the name.** If `.serv-trash` is a symlink or a file, serv refuses to start with `--trash`. If that happens while it runs, deletes give 409 and nothing is removed.
- **Write access.** serv makes `.serv-trash` at startup, even when nothing grants delete, so it won't start if the folder is missing and can't be made.

## Several folders

With [several folders](configuration.md#serve-several-folders), the write switches work inside every one of them. `=DIR` starts with a folder's name, as in `--allow-upload=photos/inbox`.

- **The top level is read-only.** You can't upload, make a folder or a file there, rename, move or delete a served folder, or move or copy anything into `/`. serv answers 403 `forbidden`: `the top level only lists the served folders, so nothing can be changed there`.
- **Moves between folders** are the same single rename as a move inside one, and need the same permissions. They work when both folders are on one filesystem and mount. Otherwise serv answers 400 `can't move between filesystems` and changes nothing: it never copies and then deletes. To do that yourself, copy, check the copy, then delete.
- **Copies between folders** work across filesystems too, and need the same permissions as any [copy](#copy-and-duplicate).
- **Trash.** Each folder has its own `.serv-trash`, so a deleted file stays in the folder it was in. Restore it from there.
- **Partial uploads** wait next to their target, so they are in the folder being uploaded to. serv finds and expires them in every folder: at startup it looks at up to 1,000,000 entries in each, so a large folder doesn't keep the others from being cleaned up.
- **Confinement.** A write never leaves the folder its URL names, not even through a link into another served folder, with or without `--follow-external-symlinks`.

## Safety checks

- **Root only.** Every write path is checked, so nothing lands outside the served folder. Writes never follow symlinks. On Unix, serv then opens the checked folder from the root without following a link and changes entries only through that open folder. If the folder is swapped for a symlink, or replaced by something that isn't a folder, between the check and the write, the request gets `409 Conflict` (`the folder changed during the request`) and nothing lands anywhere else. A folder that was moved away before the write reached it gives `404`. On Unix targets with neither `O_PATH` nor `O_SEARCH` (OpenBSD, DragonFly), the folders are opened for reading, so a write also needs read permission on every folder above the served root; serv has no path-based fallback for them. On Windows and other non-Unix platforms the checks are by name. Reads also open only what was checked; see [paths and symlinks](access-control.md#paths-and-symlinks).
- **Copies.** A copy through the API goes through the same header, `Origin`, host and sign-in checks as other API writes, and never follows a symlink in the folder it copies. API and WebDAV copies open each file at its checked location. On Unix they also compare the open file with the identity recorded when it was checked.
- **Atomic uploads.** Uploads stream to a temp file and move into place only when complete. A resumable upload's temp file is hidden and kept until it is finished or expires.
- **Cross-site protection.** Write requests to the API need an `X-Serv-Write: 1` header, which a form or link on another site can't send. A `PUT` on a file's own path needs a password instead, never serves a visitor who isn't signed in (even with `--anonymous`) or a name from a [proxy's header](auth.md#sign-in-through-a-reverse-proxy), which the proxy adds unasked as a browser does a cookie, and is refused with 403 when the browser's `Origin` or `Sec-Fetch-Site` says it came from another site. serv never approves a CORS preflight for it, even with `--cors`. When the browser sends `Origin`, it must match the host, on both. The `PUT` is off without a login that has a password, and with `-P`.
- **DNS rebinding protection.** For a request that isn't signed in with a password, which includes one named by `--auth-header`, writes only work through an IP address, `localhost` or `*.localhost`. With [`--allowed-hosts`](configuration.md#allowed-hosts), the listed hostnames work too, because serv then refuses every other host name first. A wildcard entry such as `*.example.com` trusts every subdomain of `example.com` for these writes, so list exact names unless you control every subdomain and its DNS. A name from a proxy's header is held to this on [every request](auth.md#the-hostname), reads included.
- **Auth on the network.** `--write` or any `--allow-*` flag on a non-loopback address won't start without a login: `--auth`, or `--username` and `--password`. The default addresses are every interface over IPv4 and IPv6 (`0.0.0.0` and `::`), so either add auth or bind with `-a 127.0.0.1`. A Unix socket counts as local, like loopback. `--unsafe-open-write` skips this check. Use it only on a network you trust.
- **No silent overwrites.** Rename and move check that the name is free just before they rename, and never replace an existing name unless another request takes the name in that instant. They rename inside the folders serv holds open, so a folder swapped for a link or a non-folder meanwhile is a `409` rather than a rename in the wrong place (Unix; Windows checks by name). Uploads ask before they overwrite, and can keep both files under a numbered name such as `photo (1).jpg`.
- **Idle bodies.** An upload that sends no body bytes for 60 seconds gets HTTP 408. A one-shot upload's temporary file is removed. A resumable upload can continue from the bytes already stored.
- **Size limits.** `--max-upload` caps the size of each upload.
- **File modes.** `--upload-mode 644` gives every uploaded file that mode, whatever the umask is, so another service can read it. Without the flag the umask decides. Folders always follow the umask. Unix only: on Windows serv stops with an error.
