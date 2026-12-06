# SHA-256 of a file

Plan for [#38](https://github.com/codemonkey800/serv/issues/38). Branch `feat/file-sha256`, one PR.

## Goal

Let someone check that a download arrived intact.

- **API:** `GET /<file>?hash` returns the file's SHA-256 as hex, so `curl host/big.iso?hash` can be compared with `sha256sum big.iso`.
- **UI:** every file viewer gets a checksum button that shows the digest with a copy button.
- **Cost:** the file is read in fixed-size chunks, never loaded whole. Digests are cached in memory by path, size and mtime.
- **Access:** exactly the checks a plain `GET` of the file goes through. No new flag.
- **Docs:** `docs/api.md`, plus the README, `docs/architecture.md` and `docs/access-control.md` where they list routes.

```mermaid
flowchart TD
  req["GET /file?hash"] --> layers["Middleware<br/>log, basic auth, CORS"]
  layers --> resolve["files::handle<br/>safe_path::resolve"]
  resolve -->|"folder"| bad["400 bad_request"]
  resolve -->|"missing"| fallback["usual fallback<br/>spa, proxy, 404"]
  resolve -->|"file"| cacheHit{"cached for<br/>path, size, mtime?"}
  cacheHit -->|"yes"| send["200 text/plain<br/>64 hex chars"]
  cacheHit -->|"no"| permit["wait for 1 of 2 permits"]
  permit --> blocking["spawn_blocking<br/>read 1 MiB chunks into Sha256"]
  blocking --> store["cache if the file<br/>did not change meanwhile"]
  store --> send
```

## What the code looks like today

| Fact | Where | Why it matters |
| --- | --- | --- |
| Raw-file flags (`?view`, `?browse`, `?download`) are parsed by `Flags::parse` and acted on in `serve_file` / `serve_dir` | `src/files/mod.rs` | `?hash` is one more flag there, so it inherits `safe_path`, dotfile, symlink and auth handling for free |
| WebDAV serves files through `serve_raw`, which uses `Flags::default()` | `src/files/mod.rs`, `src/dav/mod.rs` | `/dav/<file>?hash` ignores the flag without any extra code |
| Shared per-feature state lives on `AppState` (`thumbs`, `search`, `zip`) | `src/state.rs` | The hash cache goes there too |
| The folder-size route is the closest precedent: `Mutex<LruCache>` + `Semaphore` + `spawn_blocking` | `src/search/mod.rs` (`Search::size`) | Same shape for hashing |
| `sha2 0.11.3` is already in `Cargo.lock` (via `rust-embed-utils`) | `Cargo.lock` | Adding it as a direct dependency compiles nothing new |
| Access control is designed but not built; it maps SHA-256 to `read` | `docs/access-control.md` | Today "needs `read`" means "same checks as `GET` on the file" |
| The only "info panel" is the image viewer's EXIF panel | `web/src/viewers/image/info.tsx` | See decision 9 |
| The viewer chrome already has a popover pattern (`.pop` + `.menu`) and a `copyText` helper | `web/src/share/index.tsx`, `web/src/styles/base.css` | Reused for the checksum popover |

## Decisions

Nobody was asked; each open point takes the issue's wording, a docs recommendation, or the codebase's existing convention.

| # | Decision | Why |
| --- | --- | --- |
| 1 | The endpoint is `?hash` on the file URL, handled in `files::serve_file`. No `/__serv/api/hash` route. | The issue asks for `?hash` on a file URL (dufs-compatible). Living in the raw-file path gives "the same checks as reading the file" by construction, and the future `read` check on file `GET` will cover it too. |
| 2 | Only the bare key triggers it: `?hash`, alone or next to other parameters (`?download&hash`). `?hash=anything`, including `?hash=`, is an ordinary query string and serves the file. | serv is also a static site server, and `app.js?hash=3f2a1` is a common cache-buster. Returning a digest there would break pages. A bare `?hash` is not something a page uses. |
| 3 | The response is plain text: exactly 64 lowercase hex characters, no trailing newline. `Content-Type: text/plain; charset=utf-8`, `Content-Length: 64`, `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`. No JSON variant. | Same body as dufs, trivially usable from `curl` and shell comparisons, and an exact contract to test. `no-store` (as `download` uses) means a client never reuses a stale digest; the server cache makes repeats cheap anyway. One representation keeps the surface small. |
| 4 | SHA-256 only. | That is the issue. Other algorithms can come later behind a value (`?hash=sha512` is free because of decision 2). |
| 5 | No flag. Anyone who can `GET` the file can hash it. | `docs/access-control.md` lists SHA-256 as needing only `read`. dufs gates it behind `--allow-hash` because of the CPU cost; here the cost is bounded by decisions 6 to 8 instead, and a plain download already costs the same disk read. |
| 6 | Hashing runs on `spawn_blocking` with a fixed 1 MiB buffer, at most 2 files at a time (`MAX_HASHES`, a semaphore). Later requests wait for a permit. | "Stream the hash so large files aren't loaded into memory." SHA-256 is CPU-bound, so it must be off the async runtime. The cap follows `MAX_SIZE_WALKS` and `FFMPEG_CONCURRENCY` (both 2). |
| 7 | Digests are cached in memory in an LRU of 4096 entries keyed by canonical path, size and mtime. No TTL, no disk persistence. A digest is cached only when the file's size and mtime are the same before and after the read. | The issue asks for this cache and it is cheap: `lru` is already a dependency and `Search::sizes` is the same pattern (about 1 MB at most). The key is re-derived from a fresh `stat` on every request, so a changed file never gets an old digest. Persisting to `cache_dir` is not needed for size S. |
| 8 | A request whose client goes away stops hashing: a drop guard sets an `AtomicBool` that the read loop checks between chunks. Nothing runs detached from a request, and there is no in-flight de-duplication. | Without it an abandoned request on a 50 GB file would hold one of the two permits for minutes. Detached work with de-duplication would need a bounded queue and a new error; work bounded by live connections needs neither. |
| 9 | The UI is a checksum button in the shared viewer top bar (`.vacts`, before Download) that opens a popover with the digest and a Copy button. It is there for every file kind. The image viewer's EXIF panel is left alone. | The issue says "the viewer's info panel", but that panel exists only for images, and the files people verify are ISOs, archives and binaries. The top bar is the one place every viewer shares, images included. |
| 10 | The digest is computed only when the popover is first opened for a file, never on view. The request belongs to the viewed file: it is aborted when the viewer moves to another file or closes, not when the popover closes. Results are kept in a small client-side map keyed by path, size and mtime. | Hashing a large file is expensive, so it must be asked for. Closing and reopening the popover should not restart a long hash. |
| 11 | No checksum button for entries inside a zip, and none in the folder browser. | A zip entry has no file URL to put `?hash` on. A browser-row action is a separate feature. |
| 12 | `?hash` on a folder is 400 `bad_request`, checked before the slash redirect and before `index.html`. The same for anything that is not a regular file. | A script must not mistake an HTML page for a digest, and a folder's `index.html` must not be hashed in its place. A device or FIFO reached through a symlink could otherwise be read forever. `list` and `size` already answer 400 for the wrong kind. |
| 13 | The digest is of the file on disk. Precompressed siblings (`-g`, `-b`), on-the-fly compression and the `--live-reload` script do not change it. `Range` is ignored. `-e` applies as usual (`/page?hash` hashes `page.html`). | A checksum identifies the file. The docs say that live-reloaded HTML is served with a script added, so its bytes differ from the digest. |
| 14 | `?view` with an HTML `Accept` keeps winning over `?hash`. `?hash` wins over `?download`. | `?view` is already checked first in `serve_file`; keeping the order changes nothing for browsers. A digest is never an attachment. |
| 15 | `HEAD` returns the headers without reading the file. | The length is always 64, so nothing needs computing. |
| 16 | Errors: a file that can't be opened is 404 `not_found`, as raw `GET` does; a read error is 500 `internal`. A missing path goes through the usual fallback chain. | Same behaviour as reading the file. No new error code. |
| 17 | The state type is `Hashes` in a new `src/files/hash.rs`, held as `AppState.hashes`. | It is part of raw file responses, and it follows `Thumbs`, `Search` and `ZipCache`. |
| 18 | `/dav/<file>?hash` ignores the flag. | `/dav` already ignores `?view`, `?browse` and `?download`; `serve_raw` gives this for free. |

### Not doing

- A `--allow-hash` flag, other algorithms, a JSON response, a `/__serv/api/hash` route.
- Digests in listings (`Entry`), `Digest` / `Repr-Digest` headers on normal responses, a WebDAV property.
- Hashes of folders or of entries inside archives.
- Persisting digests across restarts.
- A "paste the expected hash and compare" field, a keyboard shortcut, a browser-row action.
- A new row in the README comparison table.

## Contract

This is what T2 implements, T4 consumes and T6 documents.

| Request | Response |
| --- | --- |
| `GET /a/file?hash` | 200, body = 64 lowercase hex chars, headers as in decision 3 |
| `HEAD /a/file?hash` | 200, same headers, empty body, file not read |
| `GET /a/file?download&hash` | as `?hash`; no `Content-Disposition` |
| `GET /a/file?hash=abc`, `?hash=` | the raw file, as if the parameter were absent |
| `GET /a/file?view&hash` with `Accept: text/html` | the UI shell (unchanged) |
| `GET /a/?hash`, `GET /a?hash` where `a` is a folder | 400 `bad_request`, no redirect, `index.html` not consulted |
| `GET /missing?hash` | the usual not-found chain (`--spa`, `-P`, `404.html`, 404) |
| dotfile with `--no-dotfiles`, symlink out of the root, `..`, missing basic auth | 404, 403, 400, 401: whatever a plain `GET` of that path gives |
| `GET /dav/a/file?hash` with `--webdav` | the raw file; the flag is ignored |
| `POST /a/file?hash` | 405, as today |

## Tasks

Checks, by name:

- **fmt:** `cargo fmt --check`
- **clippy:** `SERV_SKIP_WEB_BUILD=1 cargo clippy --locked --all-targets -- -D warnings`
- **test:** `cargo test --locked --no-fail-fast -- --skip html_change_sends_reload` (prefix with `SERV_SKIP_WEB_BUILD=1` when `web/` is untouched, to skip the Vite build)
- **web:** `pnpm --dir web install --frozen-lockfile && pnpm --dir web run typecheck && pnpm --dir web test`

Stage only the files a task lists. One commit per task, with the message given.

| Task | Summary | Depends on | Checks |
| --- | --- | --- | --- |
| T1 | Streaming hasher with cache, on `AppState` | none | fmt, clippy, test |
| T2 | `?hash` in the raw file handler, integration tests | T1 | fmt, clippy, test |
| T3 | `fileHash` in the web API client | none (uses the contract above) | web |
| T4 | Checksum popover in the viewer | T3 | web |
| T5 | Docs | T2, T4 | none apply (docs only) |
| T6 | Full verification | T1 to T5 | fmt, clippy, test, web, manual smoke |

T1 → T2 and T3 → T4 are independent chains and can run in parallel.

### T1. Streaming hasher with an in-memory cache

Commit: `feat(files): add a streaming SHA-256 hasher with a cache`

Files:

- `Cargo.toml`: add `sha2 = "0.11.3"` to `[dependencies]`, in alphabetical order.
- `Cargo.lock`: regenerate with a plain `cargo check` (no `--locked`, `SERV_SKIP_WEB_BUILD=1`). The only change must be `"sha2"` in `serv-cli`'s dependency list; no other package may move.
- `src/files/hash.rs` (new).
- `src/files/mod.rs`: `pub mod hash;` only.
- `src/state.rs`: `pub hashes: Arc<Hashes>`, built in `AppState::new`.

What to build in `src/files/hash.rs`:

- Constants: `pub const MAX_HASHES: usize = 2`, `const CACHE_ENTRIES: usize = 4096`, `const BUF: usize = 1024 * 1024`.
- `struct Key { path: PathBuf, len: u64, mtime: SystemTime }` deriving `Hash, PartialEq, Eq, Clone`. `path` is `Resolved::fs_path` (canonical), so a symlink and its target share an entry.
- `pub struct Hashes { cache: Mutex<LruCache<Key, String>>, permits: Arc<Semaphore> }` with `new()` and a manual `Debug` like `Search`. Use `std::sync::Mutex` and recover from poisoning the way `search::lock` does.
- `pub enum HashError { NotFound, Io(io::Error) }` with `thiserror`. `NotFound` is "could not open".
- `pub async fn sha256(&self, file: &Resolved) -> Result<String, HashError>`:
  1. Build the key from `file.fs_path`, `file.meta.len()` and `file.meta.modified()` (fall back to `UNIX_EPOCH`). Return a cache hit.
  2. `acquire_owned` a permit, then check the cache again (a request for the same file may have just finished).
  3. Create an `Arc<AtomicBool>` cancel flag and a guard that sets it on drop. Move the permit, the path and the flag into `spawn_blocking`, so the cap counts threads that are actually reading.
  4. In the blocking closure: open with `std::fs::File` (failure is `NotFound`), read `metadata()` from the handle, loop `read` into one `BUF`-sized heap buffer feeding the hasher, stop early when the flag is set, then read `metadata()` again.
  5. Insert into the cache only when size and mtime are equal before and after the read, keyed by those values. Return the digest either way.
- sha2 0.11 API, as `rust-embed-utils` uses it against this exact version: `use sha2::{Digest, Sha256}; let mut h = Sha256::new(); h.update(&buf[..n]); let out: [u8; 32] = h.finalize().into();`.
- Format the hex by hand (`write!(s, "{b:02x}")` per byte into a `String::with_capacity(64)`). Do not add a `hex` crate.

Unit tests in the module (`#[cfg(test)]`, `tempfile`, built from `Config::for_root` + `safe_path::resolve` as `src/files/mod.rs` tests do):

- Known vectors: an empty file is `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`; `abc` is `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`.
- A file bigger than two buffers with a ragged tail (for example 2 MiB + 17 bytes of non-repeating data) matches `Sha256::digest` of the same bytes.
- Cache hit: hash a file, overwrite it with different bytes of the same length, restore the old mtime with `File::set_modified`, resolve again and hash again. The digest is the old one, which proves the second call did not read the file.
- Cache miss on change: a different size, or the same size with a different mtime, gives the new digest.
- A symlink to a file and the file itself give the same digest (`#[cfg(unix)]`).
- Cancellation: the blocking function, called with the flag already set, returns without a digest and nothing is cached.
- A path that vanished between resolve and open gives `HashError::NotFound`.

Checks: fmt, clippy, test.

### T2. `?hash` in the raw file handler

Commit: `feat(files): return a file's SHA-256 for ?hash`

Files:

- `src/files/mod.rs`
- `tests/hash.rs` (new; one integration test file per area)

What to change in `src/files/mod.rs`:

- `Flags`: add `hash: bool`. In `Flags::parse`, set it only when the pair is exactly `hash` with no `=` (decision 2). The other flags keep accepting any value.
- `serve_dir`: when `ctx.flags.hash`, return 400 `bad_request` ("hash needs a file") as the first statement, before the slash redirect and the `index.html` lookup.
- `serve_file`: after the existing `?view` shell check and before the sibling and header work, `if ctx.flags.hash { return hash_response(s, ctx, &file).await; }`.
- `hash_response`:
  - `!file.meta.is_file()` gives 400 `bad_request` ("hash needs a regular file").
  - Headers per decision 3. `HEAD` returns them with an empty body and never calls `Hashes::sha256`.
  - `HashError::NotFound` maps to `path_error(PathError::NotFound)`; `Io` logs with `tracing::warn!` and gives 500 `internal`.
- `serve_raw` needs no change: its `Flags::default()` leaves `hash` false, which is what makes `/dav` ignore it. Add a unit test next to the existing `raw_*` tests only if it is cheap; the integration test below covers it.
- Add a `Flags::parse` unit test: `hash`, `download&hash`, `hash&x=1` set it; `hash=`, `hash=1`, `xhash`, `hash2` do not.

Integration tests in `tests/hash.rs`, using `common::spawn`. Every row of the [contract](#contract) gets a test:

- Digest and headers for a small file; body is exactly 64 chars matching `^[0-9a-f]{64}$`; `content-length: 64`; `cache-control: no-store`; `content-type: text/plain; charset=utf-8`; no `content-disposition`, even with `?download&hash`.
- A multi-megabyte file matches a digest computed in the test with `sha2`.
- `HEAD` is 200 with `content-length: 64` and an empty body.
- `?hash=abc` and `?hash=` return the file's own bytes and content type.
- `?view&hash` with `Accept: text/html` returns the UI shell, not a digest.
- A folder with `?hash` is 400 `bad_request`, with and without the trailing slash (no 301), and with an `index.html` inside.
- A missing path with `?hash` is 404.
- Same checks as reading: a dotfile with `c.dotfiles = false` is 404; `/%2e%2e/x?hash` is 400 (send it with a raw request line as `tests/files.rs::raw_get` does, since reqwest normalizes it); a symlink leaving the root is 403 (`#[cfg(unix)]`); with `username` and `password` set, no credentials is 401 and the right ones is 200.
- The digest follows the file: rewrite with a different size, ask again, get the new digest. Then rewrite with the same size and a different mtime (`File::set_modified`), and get the new digest.
- With `c.live_reload = true`, `a.html?hash` is the digest of the bytes on disk. With `c.gzip = true` and an `a.txt.gz` sibling, `a.txt?hash` with `Accept-Encoding: gzip` is the digest of `a.txt`.
- With `c.webdav = true`, `/dav/a.txt?hash` returns the file's bytes.
- `POST /a.txt?hash` is 405.

Checks: fmt, clippy, test.

### T3. `fileHash` in the web API client

Commit: `feat(web): add fileHash to the API client`

Files:

- `web/src/api/client.ts`
- `web/src/api/client.test.ts`

What to build:

- `export async function fileHash(path: string, signal?: AbortSignal): Promise<string>`, in the byte-routes section.
- It fetches `encodePath(path) + '?hash'` through the existing `fetchText`, trims the text, and throws `new ApiError('unknown', 'invalid hash response', 200)` unless it matches `/^[0-9a-f]{64}$/`. The check keeps anything that is not a digest, such as an HTML page from a dev server or a proxy, out of the UI.
- Server errors already arrive as `ApiError` from `send`. Aborts pass through untouched.

Tests in `client.test.ts`, in the style of the existing `requests` block:

- The URL is the segment-encoded path plus `?hash` (use a name with a space and a `#`).
- A valid body resolves to the digest; a body with a trailing newline is accepted.
- An HTML body rejects with code `unknown`.
- A 404 JSON error rejects with code `not_found`.
- The abort signal is passed to `fetch`.

Checks: web.

### T4. Checksum popover in the viewer

Commit: `feat(web): show a file's SHA-256 in the viewer`

Files:

- `web/src/viewer/checksum.tsx` (new)
- `web/src/viewer/checksum.test.tsx` (new)
- `web/src/viewer/index.tsx`
- `web/src/viewer/icons.tsx`
- `web/src/viewer/viewer.css`
- `web/src/viewer/viewer.test.tsx`

What to build:

- `IconHash` in `web/src/viewer/icons.tsx`, the Lucide `hash` glyph in the same shape as `IconExt`: `d="M4 9h16M4 15h16M10 3L8 21M16 3l-2 18"`.
- `Checksum` in `web/src/viewer/checksum.tsx`, props `{ entry: Entry }`. Follow `ShareMenu` in `web/src/share/index.tsx` for the popover mechanics.
  - Trigger: `<button class="ibtn" aria-haspopup="dialog" aria-expanded=… aria-label="Checksum" title="SHA-256 checksum" data-action="checksum">` with `IconHash`, inside a `.pop` wrapper.
  - Popover: `<div class="menu cksum" role="dialog" aria-label="SHA-256 checksum">` with an `<h3>SHA-256</h3>` and one of three bodies:

    | State | Body |
    | --- | --- |
    | loading | `<p aria-busy="true">Computing… Large files take a while.</p>` |
    | ok | a `.lnk` row: a read-only input holding the digest (`aria-label="SHA-256"`, selects itself on focus) and a `btn pri` Copy button with the `copy` icon |
    | error | `<p>Couldn't compute the checksum.</p>` and a `btn` "Try again" |

  - Copy uses `copyText` from `../share` and toasts `Checksum copied`, or `Could not copy the checksum` with `kind: 'error'`.
  - State per decision 10: a module-level `Map` keyed by `` `${path}\n${size}\n${mtime}` ``, capped at 32 entries, holding finished digests. The first open for a key calls `fileHash(entry.path, signal)`. The `AbortController` is aborted when `props.entry.path` changes or the component is disposed, never when the popover closes. Errors are not cached, so "Try again" and reopening both retry. Ignore aborts with `isAbort`.
  - Closing: a `pointerdown` outside closes it; `Escape` closes it from a capture-phase `keydown` listener that calls `preventDefault` and `stopPropagation` and refocuses the trigger, so the viewer's own `Escape` does not also close the viewer. The popover also closes when the viewed file changes.
  - Export a `resetChecksums()` test hook that clears the map.
- `web/src/viewer/index.tsx`: render `<Show when={archive() == null && !current().isDir}><Checksum entry={current()} /></Show>` in `.vacts`, just before the Download link.
- `web/src/viewer/viewer.css`:
  - `.cksum`: 340 px wide, `padding: var(--s-4)`, a column with `gap: var(--s-3)`, the heading and the note styled like `.share h3` and `.share small`. Reuse the global `.lnk` row from `share.css` as it is. Use tokens only, per `docs/design/README.md`.
  - Inside the existing `@container (max-width:700px)` block: `.vacts .pop{position:static}` and `.vtop .menu.cksum{left:12px;right:12px;top:100%;margin-top:4px;width:auto;min-width:0}`, the same treatment `share.css` gives its popover on narrow screens.

Tests:

- `checksum.test.tsx` (stub `fetch` with `vi.stubGlobal`, as `share.test.tsx` does):
  - Nothing is fetched until the button is clicked.
  - Clicking shows the loading text, then the digest in the input; `fetch` was called once with `/d/a.bin?hash`.
  - Copy calls the clipboard with the digest and shows the `Checksum copied` toast.
  - A failing request shows the error text; "Try again" fetches again and shows the digest.
  - Closing and reopening does not fetch again.
  - Changing `entry` to another file closes the popover and aborts the pending request.
- `viewer.test.tsx`:
  - The checksum button is present for a file and absent for a zip entry.
  - With the popover open, `Escape` closes the popover and the viewer stays (`mode()` is still `view`); a second `Escape` closes the viewer.

Checks: web.

### T5. Docs

Commit: `docs: document ?hash`

Files:

- `docs/api.md`
- `docs/architecture.md`
- `docs/access-control.md`
- `README.md`

What to write:

- `docs/api.md`
  - Routes block: the last line becomes `raw files; ?view / ?browse -> UI; ?download -> attachment; ?hash -> SHA-256 hex`.
  - "Raw files": a `?hash` bullet covering the [contract](#contract) and decisions 2, 3, 12, 13 and 15, including: bare key only; 64 lowercase hex characters with no newline and the four headers; folder is 400; digest of the file on disk, so `--live-reload` HTML differs; `HEAD` reads nothing; `Range` ignored; at most two files hashed at once; cached in memory by path, size and modification time; the response is sent once the whole file has been read, so a large file can take a while (raise a reverse proxy's read timeout if needed).
  - WebDAV, "What doesn't apply": add `?hash` to the `?view`, `?browse` and `?download` bullet.
  - One example near the raw-file notes: `curl 'http://127.0.0.1:8080/big.iso?hash'`.
- `docs/architecture.md`
  - Request step 4: mention that `?hash` answers with the digest instead of the bytes.
  - "The heavier features keep work off the request path": add a **Hashes** bullet (blocking thread, fixed buffer, two at a time, memory cache keyed by path, size and mtime, stops when the client leaves).
- `docs/access-control.md`
  - "Today's routes": the first row becomes `GET`, `HEAD` on a file, including `?hash`.
  - "Planned features": drop SHA-256 from the row it shares with tar download.
- `README.md`
  - URLs table: add `/a/file?hash` with "The file's SHA-256, as hex".
  - Viewers section: one sentence that every viewer has a checksum button that shows the file's SHA-256 and copies it.
  - Do not touch the comparison table or the flag table (there is no flag).

Checks: none of the CI jobs run for a docs-only change. Read the rendered Markdown once and confirm the in-page links still resolve.

### T6. Full verification

No commit unless something needs fixing; fixes go in as `fix(...)` commits naming the area.

- Run fmt, clippy, test (without `SERV_SKIP_WEB_BUILD`, so the real UI is embedded) and web.
- Manual smoke, on a scratch folder and a free port:
  - `cargo run -- -p <port> <folder>`, then compare `curl -s 'http://127.0.0.1:<port>/<file>?hash'` with `sha256sum <file>` for an empty file, a small file and one of at least 1 GB.
  - Time the large file twice; the second answer must be immediate.
  - Start a hash of the large file, kill `curl`, and confirm the server's CPU use drops within a second.
  - Open `/<file>?view`, click the checksum button, copy the digest, and compare. Check the popover at a 390 px wide window and in the dark theme. Check a file inside a zip has no button.
- Confirm `git diff main -- Cargo.lock` shows only the `sha2` line under `serv-cli`.

## Risks and notes

- **`html_change_sends_reload`** already fails on `main` and is skipped in CI; keep skipping it.
- **Windows and macOS run the Rust tests too.** Keep symlink tests behind `#[cfg(unix)]`. `File::set_modified` works on all three.
- **mtime granularity.** A rewrite that keeps both the size and the mtime is invisible to the cache, the same limit the file `ETag` has. Tests must change the size or set the mtime explicitly, never rely on the clock.
- **Long hashes behind a proxy.** Nothing is sent until the file has been read. Since a dropped request cancels the work (decision 8), a proxy that times out before a very large file finishes will never get a digest. T5 documents this; fixing it needs detached work with a bounded queue, which is out of scope.
- **Dev server.** Vite proxies only `/__serv/`, so a raw file URL with `?hash` does not reach serv under `scripts/dev.sh`. Test the UI against serv's own port, as with write mode.
- **Cancellation depends on the server dropping the handler future when the client disconnects.** T6's smoke test checks it. If hashing keeps running after `curl` is killed, report it in the PR instead of adding a workaround.
