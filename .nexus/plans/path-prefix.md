# Serve under a path prefix

Plan for [#25](https://github.com/codemonkey800/serv/issues/25). Branch `feat/path-prefix`, base `main`.

## Goal

`serv --path-prefix /files` serves everything under `/files/`, so serv can sit behind a reverse
proxy at `https://example.com/files/`. Every route honours the prefix: raw files, the `/__serv/`
API and assets, `/dav`, live reload, thumbnails, search, archives, redirects and `Location`
headers, the banner URLs and QR code, and every URL the SolidJS app builds. Requests outside the
prefix get 404. One binary serves any prefix, so nothing about it is fixed at build time. Without
the flag, behaviour is unchanged.

## Checks

| id | command | when |
| -- | ------- | ---- |
| C1 | `cargo fmt --check` | any Rust change |
| C2 | `SERV_SKIP_WEB_BUILD=1 cargo clippy --locked --all-targets -- -D warnings` | any Rust change |
| C3 | `cargo test --locked --no-fail-fast -- --skip html_change_sends_reload` | any Rust or `web/` change |
| C4 | `pnpm --dir web install --frozen-lockfile && pnpm --dir web run typecheck && pnpm --dir web test` | any `web/` change |

C3 without `SERV_SKIP_WEB_BUILD` makes `build.rs` run the real Vite build (pnpm is needed), so the
shell and asset tests run against the real UI. `html_change_sends_reload` already fails on `main`;
leave it alone.

## Decisions

No questions were open in `docs/`; each choice below is the conventional one, with the reason.

1. **Flag and env name: `--path-prefix <PREFIX>`, `SERV_PATH_PREFIX`.** The issue names the flag,
   dufs uses the same one, and the env name follows `SERV_USERNAME` / `SERV_CACHE_DIR`. No short
   flag. Default: no prefix.
2. **The proxy does not strip the prefix.** serv receives `/files/a.txt` and strips `/files`
   itself. This is what dufs (`--path-prefix`), miniserve (`--route-prefix`), Grafana and
   Prometheus do, and it is what the issue asks for ("requests outside the prefix get 404"). It
   also means serv works the same with or without the proxy in front. So: nginx `proxy_pass`
   without a URI part, Caddy `reverse_proxy` without `handle_path`.
3. **Accepted values.** `files`, `/files`, `/files/` all mean `/files`; nested prefixes
   (`/a/b`) work; empty or `/` means no prefix. Segments may only hold `A-Z a-z 0-9 - . _ ~`,
   and may not be empty, `.` or `..`. Anything else is a startup error. Why: the prefix is
   matched against the raw, still percent-encoded request path, so unreserved characters only
   means there is exactly one spelling, and the value is safe to put in headers, HTML and XML.
4. **Matching.** Byte-exact, case-sensitive, by whole segments: `/files` covers `/files/x` but
   not `/filesx`.
   - `/files` itself (no slash) is a 301 to `/files/`, query kept, like serv's folder redirect.
   - Anything else outside the prefix is a 404: the JSON error when the client prefers JSON,
     else the built-in 404 page **without** a link home. It never consults `--spa`, `-P` or
     `404.html`, and it does not name the prefix, because the secret route (#26) will be a prefix.
5. **One owner: `src/prefix.rs`.** A `PathPrefix` type owns parsing, stripping and URL
   building, and the module's `mount` function is the only place that strips. Handlers, the
   route table, `safe_path`, the CORS path checks and the auth layer keep seeing unprefixed
   paths and do not change. The rule for the rest of the code: **a URL the server writes
   (header, HTML, XML, JSON field used as a URL, banner) goes through `PathPrefix::join` or
   `PathPrefix::url`.** #29's `/__serv/health` then gets the prefix for free, and #26 only has
   to extend the `PathPrefix` value at startup.
6. **How it is mounted.** An outer `Router` whose only handler is a fallback that checks the
   prefix, rewrites the URI and calls the inner app as a service (`oneshot`). Not
   `Router::layer`: axum runs those after routing, so a rewrite there is too late. Not
   `Router::nest`: it can't redirect the bare prefix, and it hides the matching rules in axum.
   With no prefix the inner app is returned untouched, so there is no cost.
7. **Layer order (outermost first): request log, prefix, basic auth, CORS, compression,
   routes.** The log prints the path as received, including requests outside the prefix, which
   is what you compare against proxy logs. A request outside the prefix gets its 404 before
   auth, so it is never asked for credentials.
8. **Paths in JSON stay root-relative; URLs carry the prefix.** `Entry.path`, `Listing.path`,
   search results, `?path=` values and JSON bodies do not change. These do carry the prefix,
   because clients use them as they are: `Location` and `Content-Location` headers, WebDAV
   `href`s, `subtitles[].src`, the live-reload `<script>` tag, the shell's asset URLs, the 404
   page's home link, and the banner.
9. **The UI learns the prefix at runtime from the shell.** The server adds
   `<meta name="serv-path-prefix" content="/files">` to the shell's `<head>`. Not a build-time
   setting, since one binary serves any prefix. Not an inline script, because the shell's CSP
   forbids them. Not derived from `import.meta.url`, which would tie the app to the bundle
   layout and would not work in tests or the Vite dev server. A missing or malformed tag means
   no prefix.
10. **The bundle is built with a relative Vite base.** Checked with a trial build: today's
    build bakes `/__serv/assets/` into Vite's preload helper, so rewriting only the HTML would
    break lazy chunks and their CSS. With `base: './'` every chunk and asset is resolved from
    `import.meta.url`, and `index.html` references `./immutable/…`, `./favicon.svg` and
    `./theme-boot.js`. The server turns those `./` references into
    `{prefix}/__serv/assets/…` when it sends the shell (the shell is served at any path, so
    they can't stay relative). The dev server keeps `base: '/__serv/assets/'`.
11. **One owner on the web side too: `web/src/app/prefix.ts`.** Convention: `path()`, API
    `path` parameters and paths in JSON are root-relative; every URL helper (`rawUrl`,
    `viewUrl`, `browseUrl`, the `client.ts` builders) returns a browser-ready URL with the
    prefix; `location.pathname` is stripped once, in the router.
12. **Banner.** With a prefix, the Local and Network lines, the QR code and `info.lanUrls` are
    `origin + prefix + "/"` (`http://192.168.1.5:8080/files/`); the WebDAV line is
    `…/files/dav/`; `-o /x` opens `…/files/x`. Without a prefix the output is byte-for-byte
    what it is today.
13. **`-P` proxy fallback forwards the path inside the prefix** (`/files/api/x` goes upstream
    as `/api/x`) and adds `X-Forwarded-Prefix: /files`. The prefix is where serv is mounted,
    not part of the upstream's URL space, and the header is the usual way to tell it.
14. **`-r` robots.txt is served at `{prefix}/robots.txt`.** It is a route inside the mount.
    Crawlers only read the host root, which belongs to the proxy; the docs say so.
15. **The live-reload script finds its event stream from `document.currentScript.src`**, so
    the script body stays a constant. Only the injected `<script src>` needs the prefix.
16. **No `pathPrefix` field in `/__serv/api/info`.** The UI needs the prefix before it can
    call the API, so the shell is the one source.
17. **Served HTML is not rewritten.** A site with root-absolute links (`/style.css`) breaks
    under a prefix, as under any subpath deployment. The docs say to use relative links.

Ruled out: the proxy stripping the prefix, `X-Forwarded-Prefix`-driven prefixes read from
requests, a build-time prefix, `<base href>` (it would break hash links and relative fetches),
`Router::nest`, rewriting user HTML, a `pathPrefix` field in the info API.

## Context for whoever builds this

- **Server.** axum 0.8. `src/lib.rs::app` builds `api::routes()` then `layers::apply`.
  `src/api/mod.rs` is the whole route table. Handlers read `req.uri().path()` directly, so a
  rewritten URI is all they need.
- **Tests.** `tests/*.rs`, one file per area, start a real server with
  `common::spawn(|c| { … })` (`tests/common/mod.rs`); redirects are not followed. Set
  `c.path_prefix = PathPrefix::parse("/files").unwrap()` and request `/files/…`.
- **Places that write a URL today** (all must go through `PathPrefix`):
  `files::redirect_to_slash`, `dav::redirect_to_ui`, the `xml::href` call in
  `dav/propfind.rs`, `livereload::SCRIPT_TAG`, `api::livereload::SCRIPT`, the `src` in
  `api/subtitles.rs`, `ui::shell`, `fallback::default_page`, the proxy in `fallback.rs`,
  `banner.rs`, and the `-o` URL in `lib.rs::run`.
- **Web.** URLs come from `web/src/app/router.ts` (`rawUrl`, `viewUrl`, `browseUrl`,
  `parseLocation`, `shouldIntercept`) and `web/src/api/client.ts`. Hard-coded `/__serv/`
  strings also sit in `write/uploads.ts`, `browser/Grid.tsx`, `viewers/image/index.tsx`,
  `viewers/video/index.tsx` and `viewers/markdown/render.ts`.

## Tasks

Each task is one commit and leaves the listed checks green. T4 to T9 touch separate files and
can run in parallel once T3 is in.

### T1. Add the `PathPrefix` type
- **Commit:** `feat(prefix): add the PathPrefix type`
- **Files:** `src/prefix.rs` (new), `src/lib.rs` (`pub mod prefix;`)
- **Depends on:** none
- **Do:** `PathPrefix` wraps the normalized string (`""` or `/files`, never a trailing
  slash). `Default` is no prefix.
  - `parse(&str) -> Result<PathPrefix, PrefixError>`: the rules of decision 3. `PrefixError`
    implements `std::error::Error` (thiserror) with a message that names the bad part.
  - `is_empty()`, `as_str()`, `Display`.
  - `strip(&self, path) -> Stripped<'_>`: `Inside(rest)` (rest starts with `/`), `Bare`
    (path equals the prefix), `Outside`. With no prefix, always `Inside(path)`.
  - `join(&self, path) -> String`: prefix + a path that starts with `/`.
  - `url(&self, origin, path) -> String`: origin + `join(path)`.
- **Tests (unit, in the module):** normalization of `files`, `/files`, `/files/`, `/a/b`,
  `""`, `/`; rejection of `a//b`, `..`, `.`, a space, `%2F`, `?`, `é`; `strip` for inside,
  bare, `/filesx`, `/FILES/x`, `/x/files`; `join` and `url` with and without a prefix.
- **Checks:** C1, C2, C3

### T2. Add `--path-prefix` and `SERV_PATH_PREFIX`
- **Commit:** `feat(cli): add --path-prefix and SERV_PATH_PREFIX`
- **Files:** `src/cli.rs`, `src/config.rs`, `tests/cli.rs`
- **Depends on:** T1
- **Do:** `Cli.path_prefix: Option<PathPrefix>` with `#[arg(long, env = "SERV_PATH_PREFIX",
  value_name = "PREFIX", value_parser = PathPrefix::parse)]`, so a bad value is a clap error.
  `Config.path_prefix: PathPrefix`, filled in `from_args`, default in `for_root`.
- **Tests:** flag and env both parse and normalize; the flag wins over the env; `/` and an
  empty env value mean no prefix; a bad value is an error; `--help` lists the flag. Add
  `SERV_PATH_PREFIX` to `ENV_VARS` in `tests/cli.rs` so parses don't leak into each other.
- **Checks:** C1, C2, C3

### T3. Mount the app under the prefix
- **Commit:** `feat(prefix): mount the app under the prefix`
- **Files:** `src/prefix.rs`, `src/layers/mod.rs`, `src/fallback.rs`, `tests/prefix.rs` (new)
- **Depends on:** T2
- **Do:**
  - `prefix::mount(inner: Router, prefix: &PathPrefix) -> Router` as in decision 6. `Inside`:
    replace only the URI's path and query, keeping scheme and authority (the write guard reads
    the authority on HTTP/2) and the request extensions (`ConnectInfo`), then
    `inner.oneshot(req)`. `Bare`: 301 to `{prefix}/` with the query. `Outside`: the 404 of
    decision 4.
  - `fallback.rs`: give the built-in 404 page an optional home link and expose a helper for
    the outside-prefix 404 (JSON when `prefers_json`, else the page with no link).
  - `layers::apply`: after the auth layer and before the request log, call `prefix::mount`
    (decision 7).
- **Tests (`tests/prefix.rs`, prefix `/files`):**
  - `GET /files/a.txt` returns the file; `GET /files/__serv/api/info` is 200 JSON;
    `GET /files/__serv/api/list?path=/` returns root-relative paths.
  - `GET /files` and `GET /files?browse` are 301 to `/files/` and `/files/?browse`.
  - `/`, `/a.txt`, `/filesx/a.txt`, `/__serv/api/info` and `/FILES/a.txt` are 404; the JSON
    and HTML bodies never contain `files`.
  - With basic auth: outside is 404 with no `WWW-Authenticate`; inside without credentials is
    401.
  - `POST /files/__serv/api/fs/mkdir` with `--write` and `X-Serv-Write: 1` creates the folder.
  - A nested prefix `/a/b` works the same way.
- **Checks:** C1, C2, C3

### T4. Prefix file redirects, the 404 page and the proxy fallback
- **Commit:** `feat(files): prefix redirects, the 404 page and the proxy fallback`
- **Files:** `src/files/mod.rs`, `src/fallback.rs`, `tests/files.rs`, `tests/fallback.rs`
- **Depends on:** T3
- **Do:** `redirect_to_slash` builds `Location` with `PathPrefix::join`. The built-in 404
  page shows the path as requested (prefix included) and links to `{prefix}/`. The `-P` proxy
  forwards the stripped path and adds `X-Forwarded-Prefix` when a prefix is set (decision 13).
- **Tests:** `GET /files/dir?x=1` is 301 with `Location: /files/dir/?x=1`; the 404 page under
  a prefix links to `/files/`; the upstream stub sees `/api/x` and
  `x-forwarded-prefix: /files`, and no such header without a prefix.
- **Checks:** C1, C2, C3

### T5. Prefix WebDAV hrefs and the folder redirect
- **Commit:** `feat(dav): prefix hrefs and the folder redirect`
- **Files:** `src/dav/mod.rs`, `src/dav/propfind.rs`, `tests/dav.rs`
- **Depends on:** T3
- **Do:** In `propfind.rs`, wrap the one `xml::href` call with `PathPrefix::join`; children
  and `Content-Location` derive from it. `xml::href` and its unit tests stay as they are.
  `redirect_to_ui` uses `join`.
- **Tests:** under `/files` with `--webdav`: `PROPFIND /files/dav/` (Depth 1) has every
  `href` starting with `/files/dav/`; a folder asked for without its slash has
  `Content-Location: /files/dav/a/`; `GET /files/dav/a/` is 302 to `/files/a/`;
  `OPTIONS /files/dav/` still carries `DAV: 1`; `/dav/` is 404.
- **Checks:** C1, C2, C3

### T6. Prefix live reload
- **Commit:** `feat(livereload): work under a path prefix`
- **Files:** `src/livereload/mod.rs`, `src/api/livereload.rs`, `tests/livereload.rs`
- **Depends on:** T3
- **Do:** Replace the `SCRIPT_TAG` const with `script_tag(&PathPrefix) -> String`; `inject`
  takes the prefix; `maybe_inject(s, …)` keeps its signature and passes
  `&s.config.path_prefix`, so its callers don't change. In `SCRIPT`, open
  `new EventSource(new URL('livereload', document.currentScript.src))`, reading
  `document.currentScript` at the top of the script (decision 15).
- **Tests:** update the existing `SCRIPT_TAG` uses. New, under `/files` with `--live-reload`:
  served HTML holds `<script src="/files/__serv/livereload.js"></script>` and
  `Content-Length` matches; `GET /files/__serv/livereload.js` is 200 and its body has no
  hard-coded `'/__serv/livereload'`; `GET /files/__serv/livereload` is `text/event-stream`.
- **Checks:** C1, C2, C3

### T7. Prefix subtitle `src` URLs
- **Commit:** `feat(api): prefix subtitle src URLs`
- **Files:** `src/api/subtitles.rs`, `tests/media.rs`
- **Depends on:** T3
- **Do:** `Track.src` goes through `PathPrefix::join` for both the raw `.vtt` URL and the
  `/__serv/vtt?path=` URL. `Track.path` and the `path=` value stay root-relative.
- **Tests:** under `/files`, `src` is `/files/v/a.vtt` and `/files/__serv/vtt?path=/v/a.srt`,
  `path` has no prefix, and fetching each `src` as given returns 200.
- **Checks:** C1, C2, C3

### T8. Show the prefix in the banner, QR code, `-o` and `lanUrls`
- **Commit:** `feat(banner): show the path prefix in URLs`
- **Files:** `src/banner.rs`, `src/lib.rs`, `tests/banner.rs`, `tests/smoke.rs`
- **Depends on:** T3
- **Do:** Decision 12. `urls_for` keeps returning origins, so existing tests hold. `render`
  prints `prefix.url(origin, "/")` for Local and Network when a prefix is set, encodes that
  same URL in the QR code, and uses `prefix.url(origin, "/dav/")` for the WebDAV line and
  `prefix.join("/dav/")` in the warning about a real `dav` folder. `lan_urls` (used by the
  info API) applies the same rule. `lib.rs::run` opens `prefix.url(origin, path)` for `-o`.
- **Tests:** render with `/files`: Local, Network and WebDAV lines, and the QR code is of the
  prefixed URL; render without a prefix is unchanged. `GET /files/__serv/api/info` on a
  loopback bind still returns an empty `lanUrls`; unit-test the mapping in `banner.rs`.
- **Checks:** C1, C2, C3

### T9. Serve the UI shell under any prefix
- **Commit:** `feat(ui): serve the shell and its assets under any prefix`
- **Files:** `web/vite.config.ts`, `web/index.html`, `web/vite.config.test.ts`, `build.rs`,
  `src/ui.rs`, `tests/ui.rs`
- **Depends on:** T3
- **Do:**
  - `vite.config.ts`: `base` is `'./'` for `build` and stays `'/__serv/assets/'` for `serve`
    (use the `({ command }) =>` config form). `index.html`: reference `/favicon.svg` and
    `/theme-boot.js`; Vite adds the base in both modes.
  - `build.rs`: `ASSET_MARKER` becomes `./immutable/`.
  - `src/ui.rs`: a pure `render_shell(html, &PathPrefix) -> String` that replaces `./` at the
    start of every `src="…"` and `href="…"` value with `{prefix}/__serv/assets/`, and adds
    `<meta name="serv-path-prefix" content="{prefix}">` in `<head>` before the first script
    (always, with empty content when there is no prefix). `shell(s)` sends its output. Do not
    cache it in a process-wide static; tests run several prefixes in one process.
- **Tests:** unit tests for `render_shell` on a fixture string, with and without a prefix,
  and on the placeholder page (no assets, meta still added). In `tests/ui.rs`, under
  `/files`: `GET /files/?browse` has the meta tag with `/files`; every `src` and `href` in the
  shell starts with `/files/__serv/assets/` and each one fetched returns 200 (skip the asset
  loop with a note when the shell has none, as `first_asset` does today);
  `GET /files/__serv/assets/index.html` is 200. Without a prefix, the shell's URLs start with
  `/__serv/assets/` as before. In `vite.config.test.ts`, keep the dev-server assertions green.
- **Checks:** C1, C2, C3, C4

### T10. Web: read the prefix and build API URLs with it
- **Commit:** `feat(web): read the path prefix and use it for API URLs`
- **Files:** `web/src/app/prefix.ts` (new), `web/src/app/prefix.test.ts` (new),
  `web/src/api/client.ts`, `web/src/api/client.test.ts`, `web/src/write/uploads.ts`,
  `web/src/write/uploads.test.ts`
- **Depends on:** T9
- **Do:** `prefix.ts` reads the meta tag once and accepts only `^(/[A-Za-z0-9._~-]+)*$`, else
  `''`. Exports: `prefix()`, `withPrefix(url)`, `stripPrefix(url)` (`/files/a` to `/a`,
  `/files` to `/`, anything outside unchanged) and `isServUrl(url)` (true when the stripped
  URL starts with `/__serv/`). Give tests one way to set the prefix and use it everywhere.
  In `client.ts`, route every `/__serv/…` literal through one helper built on `withPrefix`;
  `encodePath` and `?path=` values stay unprefixed. `uploads.ts` uses the same helper.
- **Tests:** `prefix.test.ts` for the reader and the three helpers, with no tag, a good tag
  and a bad tag. In `client.test.ts` and `uploads.test.ts`, one case each under `/files`:
  the request URL is `/files/__serv/…` and `path=` is root-relative.
- **Checks:** C4, C3

### T11. Web: prefix navigation, raw URLs and the `/__serv/` checks
- **Commit:** `feat(web): route and link under the path prefix`
- **Files:** `web/src/app/router.ts`, `web/src/app/router.test.ts`,
  `web/src/browser/Grid.tsx`, `web/src/viewers/image/index.tsx`,
  `web/src/viewers/video/index.tsx`, `web/src/viewers/markdown/render.ts`,
  `web/src/viewers/markdown/markdown.test.tsx`
- **Depends on:** T10
- **Do:**
  - `router.ts`: `read()` parses `stripPrefix(location.pathname)`; `rawUrl` is
    `withPrefix(encodePath(p))`, so `viewUrl` and `browseUrl` follow; `shouldIntercept` lets
    the browser handle `isServUrl` links and same-origin links outside the prefix.
  - Replace the four `startsWith('/__serv/')` / regex checks (Grid, image, video ×2) with
    `isServUrl`.
  - `markdown/render.ts`: `docBase` detects a zip-entry `src` through `stripPrefix`;
    `resolveRef` builds its base from the unprefixed `encodePath(base.dir)`, because its
    result is a root-relative path.
  - Then grep `web/src` for any remaining `'/__serv/` literal or `href`/`src` fed a
    root-relative path directly, and fix what turns up.
- **Tests:** under `/files`: `parseLocation` of the stripped location gives a root-relative
  `path`; `rawUrl('/a b/c')`, `viewUrl` and `browseUrl` start with `/files/`; a click on
  `/files/__serv/download?…` and on `/other/` is not intercepted, a click on `/files/a/` is;
  a markdown link `../x.md` and image `./i.png` resolve to prefixed URLs with the right
  root-relative target. All existing tests pass unchanged with no prefix.
- **Checks:** C4, C3

### T12. End-to-end test of every route family under a prefix
- **Commit:** `test(prefix): cover every route family under a prefix`
- **Files:** `tests/prefix.rs`
- **Depends on:** T4, T5, T6, T7, T8, T9
- **Do:** One server with `/files`, `--webdav`, `--live-reload`, `--write` and basic auth off,
  and a table of requests modelled on the route list in `tests/security.rs`: each `/__serv/`
  route (info, list, search, size, meta, subtitles, zip list and entry, thumb, vtt, download,
  the fs routes, livereload, livereload.js, assets), `/dav`, a raw file, `?view`, `?download`
  and a folder. Assert each answers under `/files` with its usual status, and that the same
  path without the prefix is 404. Assert in one place the three things the issue calls out: a
  redirect's `Location`, an API call, and the shell's asset URLs.
- **Checks:** C1, C2, C3

### T13. Document the prefix and the reverse-proxy setups
- **Commit:** `docs: path prefix and reverse proxy examples`
- **Files:** `README.md`, `docs/api.md`, `docs/architecture.md`, `docs/access-control.md`
- **Depends on:** T11, T12
- **Do:**
  - `README.md`: a "Behind a reverse proxy" section with `serv -a 127.0.0.1 --path-prefix
    /files ~/share` and the two examples below; a flag-table row (`--path-prefix <PREFIX>`,
    "Also `SERV_PATH_PREFIX`"); a line under URLs; link it from the reverse-proxy bullets in
    "Security and limits". Say: don't strip the prefix at the proxy; WebDAV moves to
    `/files/dav/`; write mode behind a proxy needs the `Host` header passed on and basic auth
    (the host is no longer an IP or `localhost`); your own pages need relative links;
    `robots.txt` is at `/files/robots.txt`, so set the site's one at the proxy.
  - `docs/api.md`: a Conventions bullet for decision 8 and the 301 / 404 rules; note the
    prefix on `subtitles.src`, the live-reload tag and WebDAV hrefs where they are described.
  - `docs/architecture.md`: the prefix step in the request flow and the diagram, layer order,
    `prefix.rs` in the layout, and how the UI learns the prefix.
  - `docs/access-control.md`: one sentence in "Paths and symlinks": rules match root-relative
    paths, after the prefix is stripped.
- **Proxy examples to use (verify each against the proxy's docs before committing):**

  ```nginx
  location /files/ {
      proxy_pass http://127.0.0.1:8080;   # no path here, so /files/... is passed on unchanged
      proxy_set_header Host $http_host;
      proxy_http_version 1.1;
      proxy_buffering off;                # live reload and streamed zip downloads
      proxy_request_buffering off;        # uploads stream through
      client_max_body_size 0;             # or match --max-upload
  }
  ```

  ```caddyfile
  example.com {
      redir /files /files/
      reverse_proxy /files/* 127.0.0.1:8080
  }
  ```
- **Checks:** none of the CI jobs run for docs; run C1 as a sanity check.

## Unresolved

- The nginx and Caddy snippets were written from memory and not run against a real proxy. T13
  must check them (in particular `$http_host` versus `$host`, and that Caddy's matcher form
  does not strip the path).
- `scripts/dev.sh` and the Vite dev server are not made prefix-aware; the dev UI keeps running
  at the root. Say so in `CONTRIBUTING.md` only if someone asks for it.
- `X-Forwarded-Prefix` on the `-P` proxy (decision 13) goes slightly beyond the issue. Drop it
  in review if it is unwanted; the stripped path is the part that matters.
