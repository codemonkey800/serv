# serv's website

The static marketing site for serv, published at <https://codemonkey800.github.io/serv/>. It is
separate from the web UI in `web/`. There is no `package.json` and there are no dependencies:
the scripts use only Node's built-in modules (Node 26).

- `src/` is the hand-written source.
- `scripts/` builds and checks it.
- `dist/` is the build output. It is gitignored.

## Commands

Run these from the repo root:

```sh
node --test "site/scripts/*.test.mjs"   # unit tests for the two scripts
node site/scripts/build.mjs             # build site/dist
node site/scripts/check.mjs             # check site/dist, one line per problem
```

The build only empties `site/dist` when it is missing, empty or holds the `.nojekyll` of an
earlier build.

## Preview

```sh
serv site/dist
# or, without an installed serv
cargo run -- site/dist
```

`404.html` links under `/serv/`, so its styles and links don't resolve in a preview at the root.

## Media

Images and clips are the real captures in `docs/images/`. Reference one as `media/<name>` and the
build copies `docs/images/<name>` to `dist/media/<name>`. Don't add copies under `src/`. A
missing file fails the build. The build can't follow a path that a script assembles at run time,
so write each media path out in full.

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
- Only `<a href>` (`https:`), the canonical link and `og:` or `twitter:` meta may be absolute.

`scripts/check.mjs` enforces these and a few other rules. The value of a `data-copy` attribute
must appear word for word in the root `README.md`, so an install command can't drift from it.

## Deploying

Pushes to `main` deploy the site to GitHub Pages.
