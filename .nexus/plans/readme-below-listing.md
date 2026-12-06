# Show the README below the folder listing

Plan for [#40](https://github.com/codemonkey800/serv/issues/40). Branch
`feat/readme-below-listing`, base `main`.

## Goal

When a folder has a README, the web UI shows it rendered below the list or grid, the way GitHub
does, so a repo or docs folder reads without opening the file.

- Markdown READMEs go through the Markdown viewer's renderer and sanitizer. Nothing in a README
  can run script or act with the visitor's credentials.
- Relative links and images in the README resolve against that folder.
- The panel can be collapsed, and the choice is remembered.
- It is on by default. `--no-readme` turns it off for a server.
- The README shown is always one the listing itself returned, so every listing rule (hidden
  files, `--no-dotfiles`, symlinks that leave the root) applies without new code.

## What exists today

Facts the tasks build on. Read these files before starting a task.

| Area | File | What it gives us |
| --- | --- | --- |
| Renderer | `web/src/viewers/markdown/render.ts` | `renderMarkdown(src, base)`: markdown-it, then DOMPurify (`sanitize`), then `rewrite`, which resolves relative `href`/`src` against `DocBase.dir`. `docBase(entryPath, src)` builds the base. Ids get the `user-content-` prefix. |
| Viewer | `web/src/viewers/markdown/index.tsx` | Inline code for: fence highlighting (Shiki), Mermaid (`drawDiagrams`), `#hash` target lookup, and the article click handler. Not reusable yet. |
| Prose styles | `web/src/viewers/markdown/markdown.css` | `.md` article styles. Imported only by the viewer, which is a lazy chunk. |
| Browser | `web/src/browser/index.tsx` | Loads the `Listing`, keeps `entries()` (unfiltered) and `shown()` (filtered, sorted), renders `List` or `Grid`. Stays mounted under the viewer. |
| Views | `web/src/browser/List.tsx`, `Grid.tsx` | Each owns its `.scroll` element and a virtualized `.vlist` / `.vgrid` inside it. The list's `.lg` column header is `position: sticky`. |
| Listing | `src/api/list.rs` | `visible_name` drops dotfiles unless `hidden=1` and never with `--no-dotfiles`; `visible_meta` drops broken links and links that leave the root. |
| Kinds | `src/kind.rs` | `README.md`, `readme.markdown`, `README.mdx` are `markdown`; `README` and `README.txt` are `text`. |
| Info | `src/api/info.rs`, `web/src/api/info.ts` | `/__serv/api/info` carries feature switches such as `thumbs` (`--no-thumbs`). `currentInfo()` is the reactive copy. |
| CSP | `src/ui.rs` | `script-src 'self'`: inline script can't run even if the sanitizer missed it. `img-src *`. |
| Hash | `web/src/browser/index.tsx`, `hash.test.tsx` | In browse mode the URL hash means "select the entry with this name". |

There is no README panel in `docs/design/mockups/`. The Markdown prose in
`docs/design/mockups/viewers.html` and the list in `browser.html` are the visual references.

## Decisions

No questions were asked. Each open point takes the recommended or conventional choice.

### D1. Render in the browser, with the Markdown viewer's renderer

- The README panel calls the existing `renderMarkdown` (markdown-it + DOMPurify + link rewrite).
  No new dependency on either side, and no lockfile change.
- **Why not server-side:**
  - It needs a Rust Markdown parser and an HTML sanitizer (two new crates, a bigger binary) and
    gives a second renderer whose output differs from the viewer's. The issue asks for "the
    Markdown viewer's sanitising renderer".
  - DOMPurify sanitizes with the same HTML parser that then displays the result. A server-side
    sanitizer parses differently from the browser, which is how mutation XSS gets through.
  - The server stays a file server. The README's bytes go through the raw file route, with its
    path safety, auth and, later, the access-control `read` check.
  - Mermaid and Shiki run in the browser anyway.

### D2. The UI picks the README from the listing it already has

- No API change to `Listing`. A pure function scans `entries` (the unfiltered listing).
- **Why:** this is what "respect the listing's hidden-file behaviour" needs. Whatever the
  listing leaves out can't be shown: dotfiles with the toggle off, everything dotted with
  `--no-dotfiles`, broken symlinks, symlinks that leave the root, names that aren't UTF-8. With
  `-d false` there is no listing, so no README. Future per-folder access rules are inherited
  the same way.
- The type filter chips don't hide the README. It describes the folder, not the filtered rows.
- An empty folder, and the loading, 404, 403 and error states, show no README.

### D3. Which file counts

Matched on the whole name, case-insensitively, files only. First match in this order wins:

| Order | Name | Shown as |
| --- | --- | --- |
| 1 | `README.md` | Markdown |
| 2 | `README.markdown` | Markdown |
| 3 | `README.mdx` | Markdown |
| 4 | `README.txt` | plain text |
| 5 | `README` | plain text |

- Two names that differ only in case (possible on Linux): the one that sorts first by plain
  string comparison wins, so `README.md` beats `Readme.md` beats `readme.md`.
- **Plain text is not run through Markdown.** `README` and `README.txt` are set as text in a
  `<pre>`, like GitHub. ASCII layouts stay intact, and no HTML in them is interpreted.
- Not matched: `README.rst`, `.org`, `.adoc`, `.html`, and dotted names such as `.README.md`.
  They need other renderers; left for a later issue.
- Only the folder's own README. No fallback to `.github/` or `docs/` as GitHub does at a repo
  root: serv has no notion of a repo root, and `.github/` is a hidden folder.

### D4. On by default, `--no-readme` turns it off

- The issue's open question. serv's features are on by default with a `--no-*` opt-out
  (`--no-thumbs`, `--no-qr`, `--no-compress`, `--no-dotfiles`); `docs/access-control.md` names
  that pattern for feature switches. The issue's goal is to see the README "without opening
  it", which a default-off flag would defeat.
- An off switch is still worth having: with `--write`, anyone who can upload decides what every
  visitor of a folder sees rendered, including remote images.
- The flag only tells the UI. `Config.readme` goes into `/__serv/api/info` as `readme`, like
  `thumbs`. The server renders nothing either way.
- The UI shows the panel only when `currentInfo()?.readme` is `true`. Until info loads, and if
  it fails, there is no panel, so the switch can't be bypassed by a failed request.
- If #32 (an env var for every flag) has merged when T1 is built, give the flag
  `env = "SERV_NO_README"` and follow that plan's rules. Its naming test will say so.

### D5. Collapse is a per-browser setting

- A chevron button in the panel header. State is global, not per folder, and kept in
  `localStorage` under `serv:readme` (`'0'` is collapsed), like `serv:view` and `serv:md-raw`.
- Collapsed means nothing is fetched or rendered; the header row with the file name stays so it
  can be expanded.

### D6. Where it sits

- Inside the view's `.scroll` element, after the rows or tiles, in both list and grid. You
  scroll past the listing to reach it. The keyboard hint footer stays where it is.
- `List` and `Grid` get an optional `after` slot in `ViewProps`. The browser passes the panel.
- The panel is a sibling of the `role="listbox"` element, never inside it, so the listbox
  holds only options, and `lib/keys.ts` lets Enter and Space activate README links.
- **List header:** `.lg` and `.vlist` are wrapped in one `div` so the sticky column header
  scrolls away with the rows and doesn't float over the README. The virtualizer's
  `scrollMargin` stays `HEAD`.

### D7. Loading

- The text comes from the raw file URL (`rawUrl(entry.path)`) through `fetchText`.
- Loaded only in browse mode. The browser stays mounted under the viewer; opening
  `/docs/pic.png?view` directly must not fetch `/docs/README.md` and the Markdown chunk. Once
  loaded it stays rendered when the viewer opens over it.
- The renderer is a dynamic import, so markdown-it and DOMPurify stay out of the main bundle.
- A small in-memory cache (8 entries, keyed by `path|size|mtime`) holds loaded text, so
  switching list/grid or going back to a folder doesn't refetch, and an edited README (new size
  or mtime after a refresh) does. Failures aren't cached.
- **Size cap: 512 KiB**, about what GitHub shows. A bigger README is not fetched; the panel
  says so and links to the viewer. The cap is checked on `entry.size` and again on the text.
- A failed fetch shows a one-line note in the panel with a link to open the file.

### D8. Security

What already holds, from `render.ts` and its tests (`markdown.test.tsx`, "sanitizing"):

- `script`, `iframe`, `frame`, `object`, `embed`, `base`, `meta`, `link`, `style` and `form`
  elements are removed, with every `on*` handler and `javascript:` URL.
- Ids and names get the `user-content-` prefix, so content can't clobber app globals.
- Mermaid runs at `securityLevel: 'strict'`.
- The shell's CSP has `script-src 'self'`.
- Write routes need `POST`/`PUT` plus the `X-Serv-Write` header, which a link or image can't
  send. Every `GET` route is read-only.

What this plan adds, because a README renders without the visitor choosing to open it:

- **Paint containment.** The panel body gets `contain: paint`. It becomes the containing block
  for `position: fixed` and `absolute` descendants and clips them, so inline `style` or
  borrowed app classes (`scrim`, `menu`) can't draw over the browser's own controls. Inline
  `style` stays allowed because markdown-it's table alignment uses it.
- **Plain READMEs are set with `textContent`**, never as HTML.
- **Tests on the panel itself** (T6), not only on the renderer: script and handler removal,
  link and image rewriting, and the plain-text path, each through the mounted component.

Accepted, same as the viewer and GitHub: remote images load (`img-src *`), which tells the
image's host that someone viewed the folder. `--no-readme` is the answer for servers where that
matters.

### D9. Links inside the README

- Relative link to a file: opens the viewer (`?view`). To a folder: opens the browser. External:
  new tab with `rel="noopener noreferrer"`. All of this is `rewrite` in `render.ts`, unchanged.
- **`#fragment` links scroll to the heading and leave the URL alone.** In browse mode the URL
  hash already means "select this entry" (`hash.test.tsx`), so the panel must not write a
  heading slug there. The panel's click handler calls `preventDefault`, which also keeps the
  router's document-level handler from navigating.
- Loading a folder URL with `#installation` does not scroll the README. The hash keeps its one
  meaning.

### D10. Look

Composed from what exists; no new mockup, no new tokens, no new icons.

- A sheet below the listing: 1 px `--c-border`, `--r-lg` radius, `--c-bg` fill, no shadow.
  Outer margin `--s-5` top and bottom, `--s-4` at the sides.
- Header row, 44 px, hairline below: the collapse button (`.ibtn`, `chd` icon, rotated when
  collapsed, `aria-expanded`), the Markdown or text file glyph (`KindIcon`), the file name as a
  link to the viewer (weight 500), then the size in Geist Mono `--fs-xs` `--c-text-3`.
- Body: padding `--s-5` `--s-6`. Markdown uses the viewer's `.md` prose with the card parts
  reset (no border, radius, margin or own padding) and a 780 px measure, set on the left like
  the browser's states. Plain text uses `--font-mono` `--fs-sm`, `white-space: pre-wrap`.
- At the 640 px container width: no side margin, no side borders, no radius, body padding
  `--s-4`.
- Light and dark come from the tokens. Fenced code and Mermaid follow the theme like the viewer.

## Tasks

Nine tasks, each one commit. Commit messages are conventional (`feat(web): …`, `refactor(web): …`).

Checks, named here and referenced per task:

- **RUST**
  - `cargo fmt --check`
  - `SERV_SKIP_WEB_BUILD=1 cargo clippy --locked --all-targets -- -D warnings`
  - `SERV_SKIP_WEB_BUILD=1 cargo test --locked --no-fail-fast -- --skip html_change_sends_reload`
    (the skip variable keeps `build.rs` from running Vite; CI uses a prebuilt UI instead)
- **WEB**
  - `pnpm --dir web install --frozen-lockfile` (the worktree has no `node_modules` yet)
  - `pnpm --dir web run typecheck`
  - `pnpm --dir web test`

No task adds a dependency, so `Cargo.lock` and `web/pnpm-lock.yaml` must not change. If a task
finds it needs one after all, it updates the lockfile in the same commit and says why.

### Order

| Wave | Tasks | Note |
| --- | --- | --- |
| 1 | T1, T2, T3, T4, T5 | Parallel: no shared files, no deps |
| 2 | T6, T8 | Parallel with each other. T6 needs T3 and T4; T8 needs T1 |
| 3 | T7 | Needs T2, T5, T6 |
| 4 | T9 | Needs everything |

### T1. `--no-readme` flag and `readme` in info

- **Depends on:** nothing. **Parallel with:** T2, T3, T4, T5.
- **Files:** `src/cli.rs`, `src/config.rs`, `src/api/info.rs`, `tests/cli.rs`,
  `tests/api_list.rs`
- **Do:**
  - `cli.rs`: `no_readme: bool`, next to `no_thumbs`. Help text: "Don't show a folder's README
    below its listing."
  - `config.rs`: `pub readme: bool`. `from_args` sets `!cli.no_readme`; `for_root` sets `true`.
  - `info.rs`: `pub readme: bool` from `c.readme` (serializes as `readme`).
- **Tests:**
  - `tests/cli.rs` `switches`: add `--no-readme`, assert `!c.readme`; assert the default is on.
  - `tests/api_list.rs`: `info_defaults` expects `readme: true`; `info_reflects_flags` sets
    `c.readme = false` and expects `false`.
  - `tests/api_list.rs`, new `readme_candidates_are_listed_like_any_file`: a folder with
    `README.md`, `readme.markdown`, `README.txt` and `README` lists all four, with kinds
    `markdown`, `markdown`, `text`, `text`. This pins the contract D2 and D3 rely on.
  - `tests/api_list.rs`, new (Unix only, like the other symlink tests there): a `README.md`
    symlink that points outside the root is not listed, and is listed with
    `follow_external_symlinks`. Follow `escaping_symlink_is_omitted_unless_followed`.
- **Checks:** RUST.

### T2. `readme` in the web `Info` type

- **Depends on:** nothing. **Parallel with:** T1, T3, T4, T5.
- **Files:** `web/src/api/types.ts`, `web/src/browser/testutil.ts`,
  `web/src/api/cache.test.ts`, `web/src/app/App.test.tsx`, `web/src/share/share.test.tsx`
- **Do:** add `readme: boolean` to `Info`. Add `readme: true` to the four `Info` fixtures so
  typecheck passes. No behaviour change.
- **Checks:** WEB.

### T3. Pull the article helpers out of the Markdown viewer

- **Depends on:** nothing. **Parallel with:** T1, T2, T4, T5.
- **Files:** `web/src/viewers/markdown/article.ts` (new),
  `web/src/viewers/markdown/index.tsx`, `web/src/viewers/markdown/markdown.test.tsx`
- **Do:** a refactor with no behaviour change. `article.ts` imports `./markdown.css` and
  exports:
  - `renderMarkdown`, `docBase`, `ID_PREFIX`, re-exported from `./render`.
  - `hashTarget(root, hash)`: the viewer's `target` function, moved.
  - `enhance(root, theme, stale)`: highlights every `pre.fence[data-lang]` and calls
    `drawDiagrams`. The body of the viewer's "highlight fences and draw diagrams" effect.
  - `articleLink(e, root)`: classifies a click the way `onArticleClick` does. Returns `null`
    for clicks to ignore (not on a link in `root`, modified, non-primary, already prevented),
    else `{ kind: 'hash', href }` or `{ kind: 'internal', href }`. It does not navigate or call
    `preventDefault`; the caller decides.
  - `index.tsx` uses all three. Its behaviour (push the hash to history, `navigate` for
    internal links) stays in the viewer.
- **Tests:** every existing test in `markdown.test.tsx` passes unchanged. Add direct tests for
  `hashTarget` (prefixed and plain ids, percent-encoded hash) and `articleLink` (hash, internal,
  external, ctrl-click).
- **Checks:** WEB.

### T4. README selection, collapse state and text cache

- **Depends on:** nothing. **Parallel with:** T1, T2, T3, T5.
- **Files:** `web/src/browser/readme.ts` (new), `web/src/browser/readme.test.ts` (new)
- **Do:** no UI and no Markdown imports in this module; it is part of the main bundle.
  - `findReadme(entries): { entry: Entry; format: 'markdown' | 'text' } | null`, per D3.
  - `README_MAX = 512 * 1024`.
  - `readmeOpen()` / `setReadmeOpen(on)`: a module signal persisted under `serv:readme`,
    written like `setView` in `order.ts` (storage errors swallowed). Default open.
  - `loadReadme(entry, signal): Promise<string>`: `fetchText(rawUrl(entry.path), signal)` behind
    the 8-entry cache from D7. Rejects without fetching when `entry.size > README_MAX`, and
    when the text is longer than the cap, with an error the panel can tell apart from a failed
    fetch (for example a `ReadmeTooLarge` class).
  - `resetReadme()`: test hook that clears the cache and re-reads the persisted state.
- **Tests (`readme.test.ts`):**
  - Priority order across all five names; case-insensitive match; the case tie-break.
  - Ignored: a folder named `README.md`, `README.rst`, `.README.md`, `readme.md.bak`,
    `NOTREADME.md`.
  - Picks from whatever it is given: no README in the array, no result.
  - `setReadmeOpen(false)` writes `'0'` and survives `resetReadme()`.
  - `loadReadme`: one fetch for two calls with the same entry; a new `mtime` or `size` fetches
    again; a failure isn't cached; an entry over the cap never calls `fetch`; the URL is the
    encoded raw path (`/a b/README.md` becomes `/a%20b/README.md`).
- **Checks:** WEB.

### T5. An `after` slot in the list and grid views

- **Depends on:** nothing. **Parallel with:** T1, T2, T3, T4.
- **Files:** `web/src/browser/shared.ts`, `web/src/browser/List.tsx`,
  `web/src/browser/Grid.tsx`, `web/src/browser/browser.test.tsx`
- **Do:**
  - `ViewProps.after?: () => JSX.Element` (the `JSX` type from `@solidjs/web`, as in
    `hooks.ts`).
  - `List.tsx`: wrap `<Head>` and `.vlist` in one `div` (D6), then render `props.after?.()`
    inside `.scroll` after it.
  - `Grid.tsx`: render `props.after?.()` inside `.scroll` after `.vgrid`.
  - Nothing is passed yet, so the UI is unchanged.
- **Tests (`browser.test.tsx`):** existing tests pass unchanged (selection, scrolling,
  `scroll.w`). Add: mounting `List` and `Grid` directly with an `after` that renders a marker
  puts the marker inside `.scroll`, after the listbox, and not inside `[role=listbox]`; the
  list's `.lg` header and `.vlist` share a parent that isn't `.scroll`.
- **Checks:** WEB.

### T6. The README panel

- **Depends on:** T3, T4. **Parallel with:** T8.
- **Files:** `web/src/browser/ReadmePanel.tsx` (new), `web/src/browser/browser.css`,
  `web/src/browser/ReadmePanel.test.tsx` (new)
- **Do:** `ReadmePanel(props: { readme: { entry; format }; active: boolean })`. It is not wired
  into the browser yet.
  - Markup: `<section class="readme" aria-label={entry.name} data-readme>` with the header from
    D10 and a body `<div class="readme-bd">`.
  - When open and `active`, call `loadReadme`. Re-run when the entry's `path`, `size` or
    `mtime` changes; abort the previous request. Never start a load while collapsed or
    inactive; keep what is already rendered when `active` turns false.
  - Markdown: dynamic `import('../viewers/markdown/article')`, then
    `article.replaceChildren(renderMarkdown(text, docBase(entry.path, src)))` into
    `<article class="md">`, then `enhance`. Run `enhance` again when `resolvedTheme()` changes,
    as the viewer does.
  - Plain text: `<pre class="readme-txt">` filled through `textContent`.
  - Clicks: `articleLink`. `hash`: `preventDefault`, `hashTarget(...)?.scrollIntoView`, no
    history change (D9). `internal`: `preventDefault`, `navigate(href)`.
  - States inside the body: a quiet loading line; too large ("README.md is 2.1 MB, too large to
    show here." plus an "Open" link to `viewUrl(entry.path)`); failed ("Couldn't load
    README.md" plus the same link).
  - `browser.css`: the `.readme*` rules from D10, including `contain:paint` on `.readme-bd`,
    the `.readme .md` resets, `scroll-margin-top` for headings, and the 640 px container
    rules. Follow the file's one-rule-per-line style and use tokens only.
- **Tests (`ReadmePanel.test.tsx`)**, mounting the panel with a stubbed `fetch`; mock `mermaid`
  as `markdown.test.tsx` does:
  - Renders a heading, a table and a fenced block from a Markdown README; the header shows the
    name linking to `?view`.
  - Sanitizing through the panel: `<script>`, `<iframe>`, `<form>`, `<img onerror>`,
    `<a href="javascript:…">` leave no script, iframe or form element, no `on*` attribute and
    no `javascript:` URL in the panel.
  - Relative image `img/a.png` in `/docs/` gets `src="/docs/img/a.png"`; `../x.png` resolves to
    the parent; a relative file link becomes a `?view` URL, a folder link a browse URL; an
    external link gets `target="_blank"` and `rel="noopener noreferrer"`.
  - Clicking a relative link changes the route without a page load; clicking a `#heading` link
    leaves `location.hash` empty and calls `scrollIntoView` on the heading.
  - `README` and `README.txt` render in a `pre` whose `textContent` is the file; a `<script>`
    or `# heading` in it stays text (no `script` or `h1` element).
  - Collapse: the button flips `aria-expanded`, hides the body and persists `serv:readme`. A
    panel mounted collapsed makes no request; expanding it makes one.
  - `active: false` makes no request.
  - An entry over `README_MAX` makes no request and shows the note with the viewer link; a
    500 shows the failure note.
  - A new `mtime` on the same path fetches and renders again.
  - `browser.css` has `contain` with `paint` in the `.readme-bd` rule (read the file, as
    `styles/stacking.test.ts` does).
- **Checks:** WEB.

### T7. Show the panel in the browser

- **Depends on:** T2, T5, T6.
- **Files:** `web/src/browser/index.tsx`, `web/src/browser/testutil.ts`,
  `web/src/browser/browser.test.tsx`
- **Do:**
  - `index.tsx`: `const readme = createMemo(() => findReadme(entries()))`. Add to `viewProps`:
    `after: () => <Show when={currentInfo()?.readme === true && readme()}>{(r) => <ReadmePanel
    readme={r()} active={mode() === 'browse'} />}</Show>`.
  - `testutil.ts`: `resetAll()` calls `resetReadme()`. `stubServer` takes
    `files?: Record<string, string | number>` (raw path to body or status) and serves them for
    non-`/__serv/` paths, so the browser tests can serve a README.
- **Tests (`browser.test.tsx`, new `describe('readme')`):**
  - A folder with `README.md` shows the panel below the rows in list view and in grid view.
  - No README entry, no panel and no extra request.
  - `info.readme: false` shows no panel and makes no README request. Before info resolves there
    is no panel either.
  - Hidden behaviour: `README.md` present only in `hiddenLists` appears when the hidden toggle
    is on and not when it is off (the panel follows the listing, D2).
  - A type filter that hides the README row (`Images`) keeps the panel.
  - The empty state and the 404 state show no panel.
  - `/d/pic.png?view` opened directly makes no README request; going back to `/d/` does.
  - `refresh()` with an unchanged README makes no second README request.
  - Enter on a focused README link does not open the selected row.
- **Checks:** WEB.

### T8. Docs

- **Depends on:** T1 (flag and field names). **Parallel with:** T6.
- **Files:** `README.md`, `docs/api.md`, `docs/design/README.md`
- **Do:**
  - `README.md`: one sentence in the folder browser section (a README shows below the listing,
    sanitized, collapsible, `--no-readme` to turn it off) and a `--no-readme` row in the flags
    table after `--no-thumbs`.
  - `docs/api.md`: add `readme` to the `info` route line and its note ("`readme` is false with
    `--no-readme`"). State that the UI picks the README from the `Listing` entries and fetches
    it as a raw file, so there is no README route.
  - `docs/design/README.md`: one bullet saying the README panel has no mockup and is composed
    from the Markdown viewer's prose and the list's header row.
- **Checks:** none run in CI for docs-only changes. Run
  `SERV_SKIP_WEB_BUILD=1 cargo test --locked --test cli` to confirm the documented flag name
  matches the built one, and re-read the rendered tables.

### T9. Check it in the real app

- **Depends on:** T1 to T8.
- **Files:** none expected. Fixes go to `web/src/browser/ReadmePanel.tsx` and
  `web/src/browser/browser.css`, with a test where the fix is behaviour.
- **Do:**
  - Build the UI (`pnpm --dir web run build`), run serv on a scratch folder holding: a
    `README.md` with headings, a table, a fenced block, a Mermaid block, a relative image, a
    relative file link, a folder link, a `#heading` link, and hostile HTML (`<script>`, an
    `onerror` image, an element with `style="position:fixed;inset:0;z-index:9999"`); a
    subfolder with a plain `README`; a subfolder with 5,000 files and a README.
  - With the Playwright CLI, check and screenshot: list and grid, light and dark, 1280 px and
    390 px wide. Confirm the fixed-position element stays inside the panel, no dialog or
    script runs, the sticky column header leaves with the rows, links go where D9 says,
    collapse survives a reload, `j`/`k` and Enter still drive the listing, and the 5,000-file
    folder scrolls smoothly to the README.
  - Run serv with `--no-readme` and confirm the panel is gone.
- **Checks:** RUST and WEB, in full, on the final tree. Do not commit the screenshots.

## Out of scope

- Rendering `README.rst`, `.org`, `.adoc` or `.html`.
- A README from `.github/` or `docs/`.
- A server-side HTML listing with a README for clients without JavaScript, and WebDAV.
- Scrolling the README from a URL hash, or a table of contents.
- Proxying or blocking remote images.
- Adding `contain: paint` to the Markdown viewer itself. It has the same exposure to inline
  `position: fixed`, but the visitor opened that file on purpose. Worth its own issue.
- A README section in `docs/design/mockups/browser.html` and a README screenshot in
  `docs/images/`.

## Unresolved

- Nothing blocks the work.
- #32 (env vars) and this branch both edit `src/cli.rs` and the README flags table. Whichever
  merges second rebases; see D4 for the variable name.
