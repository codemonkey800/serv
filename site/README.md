# serv's website

The static site for serv, published at <https://codemonkey800.github.io/serv/>: a hand-written
landing page, and a page for each guide in [`docs/`](../docs). It is separate from the web UI in
`web/`.

Readers download plain HTML, CSS and JavaScript. The build (Node 26) uses three packages,
`markdown-it`, `markdown-it-anchor` and `mermaid`, pinned in `package.json` and installed with
pnpm.

- `src/` is the hand-written source. `docs.css` and `docs.js` are for the guide pages only.
- `docs-manifest.mjs` lists the guides to publish, with their titles and descriptions.
- `scripts/` builds and checks the site.
- `dist/` is the build output. It is gitignored.

## Commands

Run these from the repo root:

```sh
pnpm --dir site install --frozen-lockfile   # the build's packages
node --test "site/scripts/*.test.mjs"       # unit tests
node site/scripts/build.mjs                 # build site/dist
node site/scripts/check.mjs                 # check site/dist, one line per problem
```

The build only empties `site/dist` when it is missing, empty or holds the `.nojekyll` of an
earlier build. When a guide, a diagram or an image is wrong, the build prints every problem and
writes nothing.

## Preview

```sh
serv site/dist
# or, without an installed serv
cargo run -- site/dist
```

`404.html` links under `/serv/`, so its styles and links don't resolve in a preview at the root.

## Docs pages

The build turns `docs/*.md` into these pages, so there is no second copy of a guide to edit:

| Page | Address |
| --- | --- |
| The docs home, which lists the guides by group | `/serv/docs/` |
| One guide, `docs/<name>.md` | `/serv/docs/<name>/` |

The build also writes:

- `sitemap.xml`, where a page's `<lastmod>` is the day of the last commit that touched its source:
  the guide, `src/index.html`, or the manifest and all the guides for the docs home. A page whose
  date git doesn't know, such as an uncommitted guide or any page in a shallow clone, gets none.
- `llms.txt`, the guides by group with their descriptions, for
  [language models](https://llmstxt.org). Its introduction is `summary` in the manifest.

**These addresses are permanent.** Renaming or removing a
guide breaks links that people have saved and that search engines hold.

The icons, the logo, the footer and the theme script of a docs page are read from
`src/index.html`. Removing or renaming one of them there fails the build, which names it.
`src/styles.css` styles both kinds of page, and `src/docs.css` adds to it. `src/docs.js` has its
own copy of the theme code in `src/main.js`, and a test keeps the two in step.

Each page also has [JSON-LD](https://json-ld.org) for search engines. The landing page's is written
by hand in `src/index.html`. The build writes a guide's from the manifest, its heading and its date.
The social image's size and description are in both `src/index.html` and `scripts/docs-pages.mjs`,
and a test keeps them in step with each other and the size with the image.

### Adding a guide

1. Write `docs/<name>.md`. The name is lowercase letters, digits and hyphens. It starts with its
   one `#` heading, which is also its label in the sidebar.
2. Add it to a group in [`docs-manifest.mjs`](docs-manifest.mjs), where the order is the sidebar's
   order. `title` is the page's `<title>`, 60 characters at most. `description` is 110 to 160
   characters, not counting backticks, which mark code. No two pages share either.
3. To keep a file off the site, add it to `excluded` instead, with the reason. A `docs/*.md`
   file in neither list fails the build and the check.
4. Add it to the Documentation table in the root `README.md` and, if readers of the landing page
   should see it, to the Documentation section of `src/index.html`.

### What a guide can hold

A guide has to read well on GitHub too, so it is plain GitHub Markdown.

- Heading ids match GitHub's, so `#section` links work in both places. Changing a heading changes
  its id. The check finds the links this breaks between site pages, but not those in `README.md`,
  `CONTRIBUTING.md` or elsewhere, so search for the old id.
- The site builds its own contents list, so a hand-written `## Contents` heading and the list
  under it are left out there.
- `> [!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]` and `[!CAUTION]` become notes.
- `sh`, `bash` and `powershell` blocks get a copy button. No block is highlighted.
- Footnotes, task lists and bare URLs are not converted. Write a link as `<https://…>` or
  `[text](https://…)`.
- The only raw HTML allowed is `<p align="center">`, `<img>`, `<picture>`, `<source>` and
  `<a id="…">`. Anything else fails the build, HTML comments and a bare `<name>` included. Write
  such text as code.

### Links in a guide

Write links as they work on GitHub. The build rewrites them:

| In the Markdown | On the site |
| --- | --- |
| `https://…` or `#section` | Unchanged |
| `<guide>.md` or `<guide>.md#section`, for a published guide | That guide's page |
| `images/<file>` | The image in the build |
| Any other relative path, such as `releasing.md`, `../README.md` or a source file | The file on GitHub |
| `http://…`, any other scheme, or a path that leaves the repository | Build error |

To show a local address such as `http://localhost:8080`, write it as code.

### Images in a guide

- A guide's images are PNG, JPEG or WebP files in `docs/images/`, written as `images/<file>`.
  The build reads their size from the file.
- An image over 250 kB needs a `<name>-1280.webp` beside it, or the build fails and prints the
  [`ffmpeg` command](#media) with the right names. Wherever that copy exists, the page serves it
  through `srcset`. Animated WebPs are exempt.
- `width="…"` on an `<img>` shows it narrower. A width not used before also needs a
  `.shot[width='…']` rule in `src/docs.css`, and a test fails without one.
- Put a clip in a `<picture>`, with a still as its `<img>`. The build offers an animated
  `<source>` only to readers who haven't asked for reduced motion.

### Diagrams

A `mermaid` block is drawn to SVG during the build, without a browser, and follows the page's
theme. Each diagram needs:

- an `accTitle` and an `accDescr`, which screen readers announce
- ASCII text only, because other characters can't be measured
- no errors or warnings from Mermaid

Mermaid measures text with `scripts/geist-font-table.json`. A test fails when it no longer matches
the font the site ships. Make it again with:

```sh
node site/node_modules/mermaid/dist/cli.js font-table site/src/fonts/geist-latin-wght-normal.woff2 --family Geist --weight 400,500 -o site/scripts/geist-font-table.json
```

A Mermaid update can change how diagrams look. Before merging one, look at the diagrams on the
`architecture` and `access-control` pages, in light and dark.

## Media

Images and clips are the real captures in `docs/images/`. On the landing page, reference one as
`media/<name>` and the build copies `docs/images/<name>` to `dist/media/<name>`. A guide writes
`images/<name>` instead (see [Images in a guide](#images-in-a-guide)). Don't add copies under
`src/`. A missing file fails the build. The build can't follow a path that a script assembles at
run time, so write each media path out in full.

The heaviest screenshots also have a 1280px WebP, `<name>-1280.webp`, that `srcset` serves to small
screens. Remake it whenever you retake the original:

```sh
ffmpeg -y -i docs/images/search.png -vf scale=1280:-2:flags=lanczos \
  -c:v libwebp -quality 82 -compression_level 6 docs/images/search-1280.webp
```

## URLs

- Every local URL is relative (`media/demo.webp`, never `/media/demo.webp`), so the site works
  under `/serv/` and in a local preview.
- `404.html` is the exception: GitHub Pages serves it at any depth, so its local URLs start with
  `/serv/`.
- Nothing loads from another origin, and scripts make no network requests.
- Only `<a href>` (`https:`), the canonical link, `og:` or `twitter:` meta and JSON-LD may be
  absolute.

## Checks

`scripts/check.mjs` enforces the URL rules above on every page. It also fails when:

- a link or `#anchor`, within a page or between pages, has no target
- a link to a file in this repository on GitHub names no file
- a page lacks a title, a single `<h1>`, a viewport or a description, or an image lacks `alt`,
  `width` or `height`
- a page other than `404.html` has no canonical link or share tags (`og:` and `twitter:image:alt`)
  of its own, or shares its title or description with another
- a page other than `404.html` has no JSON-LD, or has some that doesn't parse, gives another page's
  address or names an image the build doesn't have
- `sitemap.xml` doesn't list exactly the pages, or holds a `<lastmod>` that is not a date
- `llms.txt` doesn't list exactly the guides
- a file in `docs/*.md` is neither a guide nor excluded in the manifest, or a guide has no page
- the value of a `data-copy` attribute doesn't appear word for word in the root `README.md`, so an
  install command can't drift from it

## Deploying

A push to `main` deploys the site to GitHub Pages when it changes `site/`, `docs/*.md`,
`docs/images/`, `README.md` or the Pages workflow.
