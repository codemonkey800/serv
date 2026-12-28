---
name: update-docs
description: |
  Bring serv's documentation and media up to date after code changes: README sections, the
  reference and design docs in docs/, the flags table, the screenshots in docs/images and the
  animated WebP demos. Screenshots and animated WebPs are captured from the real app and then
  finished in HyperFrames, so they come out high fidelity with deliberate motion design. Use
  when the user types /update-docs, or says "update the docs", "the README is stale", "cover
  wave N in the README", "retake the screenshots", "the screenshots are out of date", "make a
  demo webp / animated webp / gif of X", or "re-render the demo video".
user-invocable: true
argument-hint: "[what changed: PR or issue numbers, 'wave N', a feature, or 'screenshots' / 'webp <feature>']"
---

# update-docs

Input: <args> #$ARGUMENTS </args>

Three kinds of work. Do only what the change needs; most changes need text and no new media.

```mermaid
flowchart TD
  scope["1. Scope: what changed,<br/>what it made stale"] --> text["2. Text docs"]
  scope --> stills["3. Screenshots<br/>(capture, then HyperFrames still)"]
  scope --> webp["4. Animated WebP<br/>(capture, then HyperFrames film)"]
  text --> review["5. Review every page and frame"]
  stills --> review
  webp --> review
  review --> pr["6. docs: PR with Changed / Not changed"]
```

## 1. Scope

Work out what changed and what that made stale. Don't start editing until you have the list.

- **Find the changes.** PR or issue numbers: `gh pr view N --json title,body,files` / `gh issue view N`. "wave N" or "since the last docs update": the PRs merged since the last `docs:` commit (`git log --oneline -- README.md docs/`). That's only how to find them; the output never says "wave" (see §2). A feature name: grep the code for its flag and read the PR that added it.
- **List what each change touches.** Check the flags it added or renamed, its defaults, what the banner prints, the UI states it changed, routes and API fields, and any limits.
- **Check the landing page.** It repeats the README's pitch, feature copy and install commands. Add `site/src/index.html` to the list when any of those change or when a retaken landing page image changes pixel size.
- **Map each change to the docs it makes stale.** Write one row per doc or image, including the ones you checked and left alone:

| Doc or image | Stale because | Action |
|---|---|---|
| README → Also included | `--anonymous` is new | add one line linking to `docs/auth.md#permissions` |
| `docs/auth.md` | `--anonymous` is new | add a Permissions section |
| `docs/images/terminal.png` | banner gained a line | retake |
| `docs/images/demo.webp` | terminal scene shows only Root + one URL, still valid | leave |

PRs often update their own reference docs. This skill covers what sits outside any single PR: the README, the cross-cutting docs, the comparison table and the media.

## 2. Text docs

Where things live:

| File | Holds |
|---|---|
| `README.md` | The pitch: hero, Features (one `###` per headline feature, each a one-line claim, a command and a picture), Also included (one line per smaller feature, linking to its doc), Install, Quick start (five commands at most), Why serv (the trimmed comparison table), Documentation (a table of links), Security and limits (about five bullets). Reference detail never goes here |
| `docs/file-browser.md`, `docs/viewers.md`, `docs/write-mode.md`, `docs/phone-uploads.md`, `docs/auth.md`, `docs/logging.md`, `docs/webdav.md`, `docs/reverse-proxy.md`, `docs/keyboard-shortcuts.md` | user guides, one per area |
| `docs/configuration.md` | the flag table, env vars, config file, URLs, single-file mode, random route, live reload, custom headers, health check, completions |
| `docs/comparison.md` | the full comparison table. The README keeps only the rows where the tools differ most |
| `docs/api.md` | the JSON API, routes and fields |
| `docs/access-control.md`, `docs/architecture.md` | design docs. Each opens with a **Status:** line naming which issues are done and which are still proposed; update it |
| `docs/docker.md`, `docs/systemd.md`, `docs/releasing.md`, `packaging/nix/README.md` | operations |
| `site/docs-manifest.mjs` | which guides the site publishes, with each one's search title, description and sidebar group |
| `CONTRIBUTING.md` | dev setup and checks |
| `docs/demo/README.md` | how the media is made. Update it when you change the pipeline |

Rules:

- **Check against the binary, not memory.** Build it (`cargo build --release`). Diff the flag table in `docs/configuration.md` against `target/release/serv --help`. Run every command you add or change to an example, and paste real output, never invented output.
- **Comparison table claims:** the full table is in `docs/comparison.md`, and the README holds a subset of its rows; keep them in step. Check each other tool's entry against that tool's current README or docs, and say in the PR which ones you checked.
- **Describe changes, not batches.** Never write "wave" (or "wave N", "this wave") in docs, commit messages, PR titles or PR bodies. Waves are how the work was scheduled, not something a reader cares about. Say what changed: "adds `--anonymous` for read access without a login", "the banner now prints IPv6 URLs". Refer to a change by its feature and its issue or PR link.
- **Voice:** match the existing docs. Short plain sentences, present tense, the second person. Lead with what the user types. Link issues as `[#N](https://github.com/codemonkey800/serv/issues/N)`.
- **Don't duplicate.** A detail lives in one place: the README sells and orients, the guides in `docs/` hold usage detail, and the design docs and `docs/api.md` hold the internals. Link between them.
- **Keep the README short.** About 250 lines. A new feature gets one line in Also included, or a Features block if it's a headline. Its details go in the matching guide.
- **Keep the landing page in step.** When the README's pitch, feature copy or install commands change, update the matching copy in `site/src/index.html`. The site check fails if a `data-copy` command no longer appears in `README.md`. Its links to guides go to the site's pages (`docs/<name>/#section`), not to GitHub.
- **The guides are site pages too.** Every `docs/*.md` but the excluded ones is published at `/serv/docs/<name>/`. [`site/README.md`](../../../site/README.md) says what a guide can hold.
  - A new guide goes in `site/docs-manifest.mjs`, in a group or in `excluded`, or the build fails. A published one also raises the two counts in `site/scripts/docs-pages.test.mjs`.
  - Don't rename or remove a guide's file: its address is public.
  - A renamed heading changes its anchor. The site check finds the broken links between site pages; search `README.md` and `CONTRIBUTING.md` for the old anchor yourself.
  - The manifest's description of `docs/comparison.md` repeats its row count, the versions checked and the month. Change them together.
- **Check image dimensions on the landing page.** The build picks up retaken media from `docs/images/` with no extra step. If an image changes pixel size, update the `width` and `height` on its `<img>` in `site/src/index.html` too. Guide pages read sizes from the files. Whether the landing page or a guide shows it, remake its `<name>-1280.webp` copy if it has one. A guide image over 250 kB needs that copy, or the build fails. See [`site/README.md`](../../../site/README.md).
- **Alt text:** every image gets alt text that says what the picture shows, such as "Upload queue showing four files in progress". Update it when the picture changes.

## 3. Screenshots (stills)

Every still is the **real app**, captured at 2x and then finished as a HyperFrames still. Read `/hyperframes` first and follow its work loop and contract. Read `/hyperframes-cli` for `snapshot`, `check` and `render`.

### 3a. Capture the real UI

- Use the seeded fixture and the Playwright config: `docs/demo/fixture.sh` builds `/tmp/serv-demo`. `docs/demo/playwright.json` sets the 1120×630 viewport at 2x, the dark theme and reduced motion. Use the same fixture files the existing shots use, so a retake only differs where the app changed.
- **Script it.** Add each shot as a step in `docs/demo/capture.sh` (or a sibling `capture-stills.sh` that reuses its helpers), not as a one-off. The viewer, list and upload shots were taken by hand. When you retake one, move it into the script, so the next retake is one command.
- Park the pointer, wait for the UI to settle and hide transient toasts. Use the banner trick in `capture.sh` (bwrap, `HOME=/home/you`) so no real paths or hostnames appear.
- For a light-theme shot, override `colorScheme` in a second Playwright config. Don't edit the CSS.

### 3b. Finish it in HyperFrames

The capture is the content. HyperFrames supplies the framing, so every image in the README has the same finish.

- **Project:** `docs/demo/stills/`. If it doesn't exist, create it with `npx hyperframes init docs/demo/stills --skip-skills --skill=hyperframes`, and reuse the fonts in `docs/demo/video/assets/fonts/`. Make one composition per image in `compositions/` and keep the captures in `assets/capture/`. Each composition is a single held frame: put `data-no-timeline` on its root, size the root to the final pixel size of the image, and place the 2x capture at 1:1. Never scale a capture up.
- **The house look.** If `docs/demo/README.md` has no "Stills" section yet, don't invent the look on your own. Render one sample (such as `browser-list-dark`) in two or three framings: a quiet backdrop with soft depth, window chrome or none, and the padding. Show the user and record the one they pick in `docs/demo/README.md`. After that, every still uses it. Never mix framed and raw shots in one README section.
- **Fidelity rules:** don't touch the UI's pixels. No retouching, no fake data and no blur over the UI. Don't tilt the UI in 3D or apply CSS filters to the capture. Keep text crisp: the 2x capture placed 1:1, never resampled twice. Callouts or highlights are allowed only when the doc text points at that control. Keep them in the house style and on their own layer.
- **Render:** `npx hyperframes check --json` must be clean (expect the `data-no-timeline` still to pass). Then `npx hyperframes snapshot --at 0 --output <tmpdir>`. Run `file` on the PNG and confirm it is the root's full pixel size. If it isn't, render a one-frame `--format png-sequence` and take that frame.
- **Export** to `docs/images/<name>.png`. Use `.jpg` (quality around 90) only for photographic shots that are already JPEG, such as `viewer-image.jpg` and `viewer-video.jpg`. Keep each file's dimensions unless the change needs new ones, and say so in the PR. Run `oxipng -o 4 --strip safe` if it's installed.

## 4. Animated WebP

These are short films of the real app, made in HyperFrames with real motion design. `docs/images/demo.webp` is the model: its project is `docs/demo/video/` and its pipeline is `docs/demo/README.md`.

- **Read first:** `/hyperframes`, then its `references/types/launch.md` (real UI, the product on screen, the cursor), `references/motion.md` (eases, cuts, punch-ins, holds) and `/hyperframes-registry` before hand-building any transition or overlay.
- **Changing the hero demo:** edit the scenes in `docs/demo/video/compositions/`. Keep the cue times in `keys.html` lined up with the cuts in `browser.html`. Recapture with `docs/demo/capture.sh` when the UI changed.
- **A new feature clip:** make a new project under `docs/demo/<feature>/` with the same structure. Keep it to one idea in 6–12 s. The real UI does the action: the cursor causes each change on the same frame, and there are punch-ins on the control that matters. No title cards over dimmed screenshots and no invented dashboards. Bring the acting element forward at 1.6–2× and keep text at least 26 px at 1080p after a push.
- **Loop it.** A README WebP loops forever, so make the last frame hand off to the first: return to the opening state or cut on matching motion. Hold the result for about 1 s before the loop.
- **Silent.** A WebP has no audio, so skip music and sound even though `/hyperframes` suggests them for films.
- **Work loop:** follow `/hyperframes`: `check`, then `snapshot --review` at the midpoint of every scene, then `npx hyperframes preview --background` and give the user the link. Render and encode when they approve (see Encode). Check every encode with `docs/demo/check-webp.sh` before you read frames by eye.
- **Encode** with the shared encoder, not ffmpeg's `libwebp_anim`: it can't set the keyframe interval and leaves faint copies of earlier frames on the dark ground.

  ```sh
  FRAMES=/tmp/<name>-frames docs/demo/encode.sh docs/demo/<feature> docs/images/<name>.webp   # quality 88, keyframe every 4-7
  docs/demo/check-webp.sh /tmp/<name>-frames docs/images/<name>.webp                         # exits 1 on ghosting
  ```

  `encode.sh` takes optional `QUALITY KMIN KMAX` after the output path. `FRAMES=dir` renders into `dir` (clearing its `frame_*.png` first); add `REUSE=1` to encode the frames already there instead, to try other settings from one render, and leave it off after any edit to the composition, or the check passes against stale frames. It renders a lossless 24 fps PNG sequence and encodes it with `docs/demo/webpanim.c`. Give the clip a `docs/demo/<feature>/encode.sh` wrapper that holds its settings and runs the check, as `docs/demo/video/encode.sh` does. Budget about 3 MB, the size of `demo.webp`. If it's over budget, in this order: shorten holds (a new clip only), lower the quality (not below the point where the check fails; the hero is q81), widen the keyframe spacing, and turn any exit that ghosts into a one-frame cut. If the check fails instead, go the other way: raise the quality or tighten `KMIN`/`KMAX`, then cut the exit that ghosts. Never fade an element out to the dark ground. Don't go below 1120 px wide. `docs/demo/README.md` ("Encoding") explains the gates.
- **Embed** it the way the README hero does: a `<picture>` with the WebP as the `<source>` and a still `<img>` fallback with alt text that narrates the clip.

## 5. Review

Look at everything you made before you call it done.

- **Stills:** Read every new PNG and compare it with the old one (`git show HEAD:docs/images/<name>.png > /tmp/old.png`). Check what changed, what didn't, that the text is sharp, and that no real paths or hostnames show.
- **WebP:** run `docs/demo/check-webp.sh <frames-dir> docs/images/<name>.webp` and fix any failed gate first. Then pull frames and read them with `ffmpeg -i docs/images/<name>.webp -vf "select='not(mod(n\,24))'" -vsync 0 /tmp/f%03d.png`. Check the first and last frames for the loop seam. Confirm the frame count and duration with `ffprobe`.
- **Text:** read each edited section rendered (the PR's rich diff on GitHub). Check that links resolve and that the image paths and dimensions in `<img width=…>` still fit.
- **Site:** after any change under `docs/`, to `README.md` or to `site/`, run these from the repo root:

  ```sh
  pnpm --dir site install --frozen-lockfile
  node --test "site/scripts/*.test.mjs"
  node site/scripts/build.mjs
  node site/scripts/check.mjs
  ```
- Offer to copy the media to `/storage/files` so the user can review it at `https://files.lilnas.io/<path>`.

## 6. Hand off

- Commit only when the user asks. Use a `docs:` prefix and name the changes, for example `docs: cover per-folder permissions and --random-route, retake the upload screenshot`.
- Write the PR body the way earlier docs PRs do (#57, #70), but without their "wave" wording. Include a **README** section with one bullet per change, a **Screenshots** section with what was retaken and why, and a **Not changed** section listing each image or doc you checked and left alone, with the reason.
- Commit `docs/demo/**` sources (compositions, capture scripts, captures) with the images, so the next update can rerun them. Don't commit `renders/*.mp4` unless the repo already tracks that render.
