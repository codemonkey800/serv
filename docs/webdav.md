# WebDAV

`serv --webdav` mounts the folder at `http://host:port/dav/`, so `/dav/a.txt` is `<root>/a.txt`. With [several folders](#several-folders), `/dav/` lists them instead. Add the flag, then mount it from your OS or rclone:

| Client | Mount |
| ------ | ----- |
| macOS Finder | Go > Connect to Server (`Cmd-K`), then enter `http://host:port/dav/` |
| Windows | `net use Z: http://host:port/dav/` |
| rclone | `rclone lsf :webdav: --webdav-url http://host:port/dav/ --webdav-vendor other` |
| davfs2 (Linux) | `mount -t davfs http://host:port/dav/ /mnt/dav` |

With `--path-prefix /files`, the mount is at `/files/dav/`. The protocol details are in the [WebDAV section of the API reference](api.md#webdav).

## Who can write

Everyone who can read can list and download. A user signed in with a password whose rules grant a write permission can also save files (`PUT`), make folders (`MKCOL`), delete, rename and move, copy (`COPY`) and lock. A user with no write permission gets a read-only mount. The banner says which one you get.

Each verb needs what its API twin needs:

| Verb | Needs |
| --- | --- |
| `PUT` a new file | `upload` |
| `PUT` over an existing file | `upload` and `delete` |
| `MKCOL` | `mkdir` |
| `DELETE` | `delete` |
| `MOVE` | `rename` at both ends within one rule. Across rules, `read` and `delete` at the source and `upload` at the destination, plus `mkdir` there for a folder. Replacing an entry also requires `delete` there. |
| `COPY` | `read` on the source, `upload` or `mkdir` at the destination |
| `LOCK` | Any write permission (`upload`, `mkdir`, `rename`, `delete`, or `edit`) at the path or its parent for a file. A folder needs one in the folder itself at both `Depth: 0` and `Depth: infinity`. |
| `LOCK` refresh and `UNLOCK` | The caller must own the lock and still meet the write permission rule at the request path. |

For `MOVE`, a rule boundary in either the requested paths or the real locations requires the cross-rule permissions at both locations. The request guard accepts `rename` in any rule, or both `delete` and `upload`, which can come from different rules.

- **Text editors.** A user with only `edit` can save text files.
- **Missing folders.** A `PUT` never creates missing folders, so clients make them first.
- **Folder removal.** On Windows and other non-Unix platforms, `DELETE` on a folder and `COPY` with `Overwrite: T` (the default) over a folder return `409 Conflict` (`recursive folder deletion is unavailable on this platform`). This applies even to an empty folder. `MOVE` can still replace a folder and leaves the old folder hidden on disk.
- **Trash.** With [`--trash`](write-mode.md#trash), `DELETE` moves the entry to the trash. What `PUT`, `MOVE` or `COPY` replaces doesn't go there.
- **Folder swaps.** On Unix, a write that finds its folder swapped for a link, or replaced by something that isn't a folder, gets `409 Conflict` (`the folder changed during the request`) and changes nothing elsewhere. See the write-mode [safety checks](write-mode.md#safety-checks).
- **No anonymous writes.** Anonymous visitors never write over WebDAV, even with `--write` on localhost or on a host in `--allowed-hosts`, or with a rule that gives `anyone` upload. Neither does a name from a [proxy's header](auth.md#sign-in-through-a-reverse-proxy) (`--auth-header`): WebDAV writes need a password.
- **Login prompt.** Once a user has a password, a request under `/dav/` with no `Authorization` always gets a 401 with a challenge, even when `anyone` can read or a proxy's header names a user. When no user has a password there is no prompt, and `/dav/` is read-only. See [Logins and permissions](auth.md#what-a-caller-without-read-sees).

## Several folders

With [several folders](configuration.md#serve-several-folders), `/dav/` is a collection with one child for each folder the caller can read, and `/dav/NAME/` is what `/dav/` is for a single folder. Mount the top to see them all, or one folder's URL.

- **The top is read-only.** A write verb on `/dav/` or on a folder itself, as the target or the `Destination`, gets a 403. A folder can be the source of a `COPY`.
- **`OPTIONS` goes by the rules alone**, so at `/dav/` it may list write verbs that then get the 403.
- **Between folders.** `MOVE` works when both are on one filesystem and mount, else it gets a 400 and changes nothing. `COPY` works across filesystems too.
- **A folder can't be named `dav`.** serv refuses to start.

## Per-folder permissions

`OPTIONS` tells each user which verbs work where, so a user who may write only in `drop` gets a read-only mount at `/dav/` and a read-write one at `/dav/drop/`. Mount that folder's URL. With the write door open, `OPTIONS` lists `MOVE` when the caller holds `rename` at the path or its parent, or holds `delete` there and `upload` in any rule. Rules are set as in [Logins and permissions](auth.md#rules-in-the-config-file).

## Locks and copies

- **Locks are in memory.** Finder and Office lock a file while it is open. serv keeps exclusive locks, up to an hour each, only until it restarts, and they stop other WebDAV writers: the browser and the API don't look at them. A lock belongs to the user who took it.
- **Lock limits.** Each caller can hold up to 256 live locks, and the server can hold up to 4096 total. A new lock over either limit gets `507 Insufficient Storage`. An omitted timeout or `Timeout: Second-0` grants ten minutes.
- **Copy limits.** `COPY` copies at most a million entries, never follows symlinks, skips what the caller can't read, and answers `207` with the entries that failed when only some did. Recursive copies have a 64 GiB total limit on regular file sizes, alongside the per-file `--max-upload` limit. If the tree exceeds 64 GiB at the initial check, the server returns `507 Insufficient Storage` before changing the destination. If it exceeds the limit during copying, the server stops and includes a `507` entry in the `207` response. Files already copied remain in place.
- **Properties.** `PROPPATCH` is accepted and ignored: serv stores no properties.

## Clients

- **Tested on macOS Finder.** It mounts, lists and reads files. Saving, locking and copying are covered by serv's own tests but haven't been tried against Finder. Windows Explorer, rclone and davfs2 writes are expected to work but haven't been tested either.
- **Windows and Basic auth.** Windows allows Basic auth over plain HTTP only after you set the DWORD `HKLM\SYSTEM\CurrentControlSet\Services\WebClient\Parameters\BasicAuthLevel` to `2` and restart the WebClient service.
- **Windows file size.** Windows refuses files over about 50 MB until you raise `FileSizeLimitInBytes` under the same registry key.
- **Finder's probes.** Finder asks for names like `.DS_Store` and `._*` that serv always answers with 404, so the request log gets noisy. They are never stored either: creating one is refused with 403, so a Finder copy of a file with extended attributes may complain about its `._*` sidecar.
- **Clear text.** Basic auth over plain HTTP sends the password unencrypted. On a network you don't trust, use `--tls` or a [TLS reverse proxy](reverse-proxy.md).

## Limits

- **Flag conflicts.** `--webdav` can't be combined with `-d false`, because PROPFIND is a folder listing. It can't be used when serving a [single file](configuration.md#serve-one-file) either.
- **Big folders.** A `PROPFIND` with `Depth: 1` on a folder with more than 100,000 entries gets `507 Insufficient Storage` with a JSON `too_many_entries` error, so a client can't list it. `Depth: 0` on the folder, and `GET` of its files by URL, still work.
- **A folder named `dav`.** While the flag is on, a `dav` folder in the root is shadowed at its regular URLs. The banner warns about it. With several folders, one [named `dav`](#several-folders) stops serv instead.
- **Original bytes.** `GET /dav/<path>` returns a file without the script that `--live-reload` adds to HTML. See [Upload from a script](write-mode.md#upload-from-a-script).
