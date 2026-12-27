# README demo video

`docs/images/demo.webp` is rendered from real captures of the app with [HyperFrames](https://hyperframes.heygen.com).

```sh
cargo build --release
docs/demo/fixture.sh                 # demo folder in /tmp/serv-demo (Pictures/, Documents/)
docs/demo/capture.sh                 # banner, QR and 2x UI states -> video/assets/capture/
cd docs/demo/video
npx hyperframes preview              # optional: scrub and edit in the browser
./encode.sh                          # -> ../../images/demo.webp, then checks it for ghosting
```

- `fixture.sh` needs ffmpeg and playwright-cli (for the PDF). Its output is seeded, so reruns match.
- `capture.sh` needs playwright-cli, and bwrap so the banner reads `/home/you/Pictures`. `playwright.json` sets the viewport (1120x630 at 2x), the dark theme and reduced motion. `S=name` sets the playwright-cli session name (default `serv-demo-capture`).
- `video/` holds one scene per file in `compositions/`: `terminal.html`, `browser.html` and `keys.html`. The key-cap times in `keys.html` line up with the cuts in `browser.html`.
- `encode.sh` uses the shared encoder (see [Encoding](#encoding)) at quality 81 with a keyframe every 4-6 frames, then runs `check-webp.sh` and exits non-zero if a gate fails. It writes 3.04 MB, about the 3 MB budget. The clip is written to `docs/images/demo.webp` only when the check passes. `OUT=file` writes somewhere else, `FRAMES=dir` keeps the rendered frames, and `REUSE=1` with it encodes the frames already in `dir` instead of rendering (leave it off after editing a composition).
- **Why not the edit clip's settings?** Quality 88 with 4-7, the edit clip's first settings, is about 3.6 MB here, over budget, and it still fails the check. Quality 81 with 4-6 is the highest quality that passes every gate and fits. Wider keyframe spacing (4-7, 5-7) let the ghost of a window persist into the holds that follow it.
- **One exit is a cut.** The browser folds back toward the terminal's URL, still opaque, and `browser.html` hides it at 8.8 s (11.1 s in the film), about two thirds through the fold. Fading it out, or cutting after the fold ended, left a faint copy of the window on the dark ground. The terminal and the key caps still fade out; the check passes with them. If a retake fails the check, cut those next.

## Encoding

Every clip made with `docs/demo/encode.sh` (the hero and the edit clip) is encoded the same way. The phone and resume clips still use ffmpeg, as described below, and were not re-encoded.

```sh
docs/demo/encode.sh PROJECT OUT.webp [QUALITY KMIN KMAX]   # defaults: 88 4 7
FRAMES=/tmp/frames docs/demo/encode.sh docs/demo/video /tmp/a.webp 84 4 7   # renders into /tmp/frames and keeps them
REUSE=1 FRAMES=/tmp/frames docs/demo/encode.sh docs/demo/video /tmp/b.webp 80 4 6   # new settings, same frames
docs/demo/check-webp.sh /tmp/frames /tmp/b.webp
```

- `encode.sh` renders the project as a lossless 24 fps PNG sequence, scales it to 1280 wide with lanczos and pipes the pixels into `webpanim.c`, which encodes with libwebp's `WebPAnimEncoder`. It needs a C compiler, libwebp (with `libwebpmux`) and ffmpeg. `HF=...` overrides the pinned HyperFrames command.
- **`FRAMES=dir` and `REUSE=1`.** `FRAMES=dir` renders into `dir` and keeps the frames; it first deletes any `frame_*.png` already there (and nothing else), so stale frames can't leak in. `REUSE=1` skips the render and encodes the `frame_*.png` already in `dir`, which lets you try several settings from one render. Nothing checks that those frames match the composition, and `check-webp.sh` passes against the same frames, so leave `REUSE` off after editing the composition or after an interrupted render. `encode.sh --size FRAMES_DIR` prints the `WxH` the encoder will use.
- A PNG source is lossless, so frames the film holds are identical and the encoder merges them. An H.264 render adds noise that stops that and costs bytes in every frame.
- **Keyframes.** Between keyframes, the encoder keeps the previous picture wherever a pixel is within a tolerance of the new one, and the tolerance grows as quality drops. Faint residue of a moved or faded element can stay on the dark ground until the next keyframe. `KMIN KMAX` forces one every `KMIN` to `KMAX` frames (`encode.sh` requires `KMAX > KMIN` and `KMIN >= KMAX / 2 + 1`; libwebp would clamp other values). Closer keyframes clear residue sooner and cost bytes. Residue left by the last moving frame before a hold stays for the whole hold, so the frame that ends a fade matters most.
- **Why not ffmpeg's `libwebp_anim`?** It can't set the keyframe interval or mixed lossy/lossless frames, and it never inserts a keyframe after frame 0, so residue lasts until the loop restarts. On the hero at `-q:v 80` it leaves a faint copy of earlier frames on the dark ground. That is the ghosting [#98](https://github.com/codemonkey800/serv/issues/98) fixed.
- **`check-webp.sh FRAMES_DIR CLIP.webp`** decodes the clip with libwebp's `WebPAnimDecoder` and diffs it against the frames it was encoded from (`encode.sh --rgba` supplies them, so the source is the encoder's exact input). It looks only at flat dark areas, so lossy ringing around text doesn't count. `TSV=file` saves one row per source frame and `DECODED=file` saves the decoded RGBA frames, for making diff images. It exits 1 when a gate fails:

| Gate | Limit |
|---|---|
| Structure | canvas size, loop forever, duration = source frames at 24 fps |
| Held frames, largest error | 9 or less |
| Held frames, pixels over 3 | fewer than 500 in any one frame |
| Loop seam (last frame vs frame 0), largest error | 5 or less |
| Loop seam, pixels over 3 | fewer than 500 |
| Moving frames, largest error | reported only, a warning over 8 |

- **Where the limits come from.** Errors are out of 255, in the largest channel. The first limits tried were 4 and 4, but the edit clip, accepted as clean in [#96](https://github.com/codemonkey800/serv/pull/96), failed them, so the held-frame and seam limits are the edit clip's own numbers. The pixel counts are the strict part: the edit clip's worst held frame has 177 pixels over 3, and the ghosting this check exists to catch has tens of thousands. ffmpeg's `libwebp_anim` at q80 on the hero fails with a held-frame error of 21, 224,389 pixels over 3 and a seam of 10.
- **Fixing a failure.** In this order: raise the quality, tighten `KMIN`/`KMAX` (closer keyframes), then turn the exit that causes the ghost into a one-frame cut. Fade nothing out to the dark ground. Lowering the quality or widening the keyframe spacing is only for a clip that is over the size budget (and then only as far as the check still passes). `TSV=file` shows which frames fail.

## Stills

The screenshots in the README and `docs/` are real captures. The browser, menu and viewer ones are shown raw; the others are finished in HyperFrames so they share one look.

```sh
cargo build --release
docs/demo/fixture.sh                 # demo folder in /tmp/serv-demo
docs/demo/launch-kit.sh              # "Launch kit" folder in /tmp/serv-launch-kit
docs/demo/capture-stills.sh          # raw stills -> docs/images/, the other captures -> stills/assets/capture/
docs/demo/stills/render.sh           # every framed still -> docs/images/<name>.png (or name some)
```

- `launch-kit.sh` builds the folder behind the browser and viewer stills: a README, photos (one with EXIF data), videos with a subtitle file, music, sales data, source files, fonts and a PDF report. Its text files are committed in `launch-kit/`, and it needs a built serv and playwright-cli to print the PDF. Rerunning it gives the same folder, apart from the PDF's timestamps.
- The browser, menu and viewer shots are `browser-list-dark`, `browser-grid-dark`, `context-menu` and `selection-bar` (both in `docs/file-browser.md`) and `viewer-*`. `ONLY=kit` takes all of them. They have no composition: the script writes each capture straight to `docs/images/`, as JPEG for the four photographic ones. The browser, menu and selection bar shots run serv with `--write`, so the header shows New folder, New file, New paste and Upload. At 1280 wide that header takes two rows.
- **Fonts.** The UI's font stack ends in `system-ui`, which headless Chromium may take from a monospace fontconfig default. The list, menu, selection bar and viewer shots set `FONTCONFIG_FILE=fonts-sans.conf` to get a sans (Adwaita Sans), as a desktop browser shows it. The grid and the clips keep the browser's default.
- `capture-stills.sh` takes each shot with playwright-cli. `write-upload` uses `playwright-light.json` (1440x810 at 2x, light theme) and throttles uploads to 64 KB/s, so the queue shows real progress. `search` uses the same light theme at 1280x600, on a copy of the fixture with set file dates. `ONLY=search` takes one shot. To take several at once, give each run its own `S=name`, the playwright-cli session name.
- `terminal` is the startup banner. `capture-stills.sh` runs serv in its own namespaces (it needs unshare, bwrap and the `veth` kernel module), so the output is real but shows no path or address of your machine. `render.sh` runs `fill-terminal.py`, which copies the captured text into the composition. The banner shows serv's version, so retake it after a release: `ONLY=terminal docs/demo/capture-stills.sh && docs/demo/stills/render.sh terminal`.
- `stills/compositions/<name>.html` is one held frame (`data-no-timeline`) at the image's final size, with the capture placed 1:1. `render.sh` renders it as a one-frame PNG sequence, so the capture is never resampled.
- **House look:** the demo's ground (`#0a0d14` with brand purple rising from the top left and a faint blue from the bottom right), 128 px of padding at 2x, and the capture in a card with 28 px corners, a soft drop shadow and a 2 px hairline. No window chrome, except the plain title bar on `terminal`, which matches the clips. Use it for every new still except the browser, menu and viewer ones, which stay raw, and don't mix framed and raw shots in one README section.
- `check` warns that each composition is not mounted from `index.html`. That is expected: each still renders on its own with `render -c`.

## Phone clip

`docs/images/phone.webp` (in Quick start) shows the banner's QR code handing off to a phone, which takes a photo straight into the folder.

```sh
docs/demo/capture-phone.sh           # banner, QR and 2x phone screens -> phone/assets/capture/
cd docs/demo/phone
npx hyperframes render --quality delivery -o renders/phone.mp4
ffmpeg -i renders/phone.mp4 -vf "fps=24,scale=1280:-1:flags=lanczos" \
  -c:v libwebp_anim -lossless 0 -q:v 90 -compression_level 6 -loop 0 ../../images/phone.webp
```

- `capture-phone.sh` serves a copy of the fixture's `Pictures/` with `--write --auth you:pw`, since write mode on a network address needs a login. `playwright-phone.json` sets a 390x844 touch screen at 2x (so the app shows its touch Upload menu), the dark theme and the login.
- Every tap is a real Playwright tap. Take photo opens the camera input, and the script hands it `image.jpg`, uploaded at 96 KB/s so the queue shows progress. `taps.txt` records where each tap landed; `compositions/phone.html` draws its touch dots there.
- The clip is encoded at `-q:v 90`: at 80, the lossy encoder leaves faint ghost blocks on the dark ground after slow fades and camera moves. Exits in the clip end on a one-frame cut for the same reason.

## Resumable upload clip

`docs/images/resume.webp` (the README's "Resumable uploads") is made the same way from `resume/`.

```sh
docs/demo/resume/capture.sh          # one real upload with a dropped connection -> resume/assets/capture/
cd docs/demo/resume
npx hyperframes render --quality delivery -o renders/resume.mp4
ffmpeg -i renders/resume.mp4 -vf "fps=24,scale=1280:-1:flags=lanczos" \
  -c:v libwebp_anim -lossless 0 -q:v 100 -compression_level 6 -loop 0 ../../images/resume.webp
```

- `capture.sh` serves a temp copy of `Documents/` with `--write`, clicks Upload and throttles the upload to 420 KB/s. Once serv holds about 45% of the file, it kills serv (the open request fails and the row shows **Resuming…**) and takes the page offline. Then it restarts serv on the same port and goes back online. The frames become `upload.mp4` (real time), `open.png` is the opening state, and `cues.json` records when each event happened and the `Upload-Offset` of every request.
- `compositions/upload.html` cuts the recording into five pieces, speeds the upload up 1.6x and shortens the offline wait. The cue times in its comments come from `cues.json`, so a new capture needs them checked.
- Encode at `-q:v 100`. At 80 to 95 the WebP encoder treats near-black pixels as unchanged, and the queue panel leaves faint blocks on the background after the camera pulls back.

## Edit clip

`docs/images/edit.webp` shows edit in place: click Edit on `server.rs`, change a line, save with `mod+S`, then a second save that hits the conflict bar and goes through with Overwrite. `docs/images/edit.png` is its still fallback.

```sh
cargo build --release
docs/demo/fixture.sh                 # demo folder in /tmp/serv-demo
docs/demo/edit/capture.sh            # 2x UI states and pointer targets -> edit/assets/capture/
cd docs/demo/edit
npx hyperframes preview              # optional: scrub and edit in the browser
./encode.sh                          # -> ../../images/edit.webp and edit.png
```

- `capture.sh` runs serv with `--allow-edit` on a copy of the fixture's `Documents/`, takes one screenshot per state (hover, selection, each typed key, saved, conflict) and writes the pointer's click targets to `targets.json`. Between the two saves it changes `server.rs` on disk, which is what makes the second save conflict.
- `compositions/editor.html` holds the captures, the camera and the pointer; `keys.html` holds the ⌘S and ⌫ key caps. Each cut lands on the click or key that causes it. The pointer targets in `editor.html` (`T`) are copied from `targets.json`, and the `LINE` framing is set so the punch-in shows "unsaved changes" and the `/healthz` line together, below the viewer's header. After a recapture, copy the new targets across and check that framing with `npx hyperframes snapshot`.
- `encode.sh` is a wrapper over the shared encoder (see [Encoding](#encoding)) at quality 86 with a keyframe every 5-8 frames, and copies frame 188 (7.8 s) to `edit.png`. It runs `check-webp.sh` and writes `edit.webp` and `edit.png` only when the check passes. `IMAGES=dir` writes there instead of `docs/images`, and `FRAMES=dir` keeps the frames (`REUSE=1` encodes the ones already there).
- **Why q86 with 5-8.** Syntax highlighting in the editor made the clip bigger: q88 with 4-7 passes the check but is 3.5 MB. q86 with 5-8 passes at 3.2 MB, a little over the 3 MB budget. Every lower setting tried (q82 to q85, or spacing 6-9) fails the seam or held-frame gate.
- The clip ends on the window, still opaque, shrinking away, and the loop cuts to frame 0, the empty ground. A fade to the ground left a faint copy of the window at the loop seam. Fade nothing out to the dark ground: cut instead.
