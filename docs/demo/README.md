# README demo video

`docs/images/demo.webp` is rendered from real captures of the app with [HyperFrames](https://hyperframes.heygen.com).

```sh
cargo build --release
docs/demo/fixture.sh                 # demo folder in /tmp/serv-demo (Pictures/, Documents/)
docs/demo/capture.sh                 # banner, QR and 2x UI states -> video/assets/capture/
cd docs/demo/video
npx hyperframes preview              # optional: scrub and edit in the browser
npx hyperframes render --quality looks -o renders/demo.mp4
ffmpeg -i renders/demo.mp4 -vf "fps=24,scale=1280:-1:flags=lanczos" \
  -c:v libwebp_anim -lossless 0 -q:v 80 -compression_level 6 -loop 0 ../../images/demo.webp
```

- `fixture.sh` needs ffmpeg and playwright-cli (for the PDF). Its output is seeded, so reruns match.
- `capture.sh` needs playwright-cli, and bwrap so the banner reads `/home/you/Pictures`. `playwright.json` sets the viewport (1120x630 at 2x), the dark theme and reduced motion.
- `video/` holds one scene per file in `compositions/`: `terminal.html`, `browser.html` and `keys.html`. The key-cap times in `keys.html` line up with the cuts in `browser.html`.

## Stills

The README screenshots are real captures, finished in HyperFrames so they share one look.

```sh
cargo build --release
docs/demo/fixture.sh                 # demo folder in /tmp/serv-demo
docs/demo/capture-stills.sh          # 2x captures -> stills/assets/capture/
docs/demo/stills/render.sh           # every still -> docs/images/<name>.png (or name some)
```

- `capture-stills.sh` takes each shot with playwright-cli. `write-upload` uses `playwright-light.json` (1440x810 at 2x, light theme) and throttles uploads to 64 KB/s, so the queue shows real progress.
- `stills/compositions/<name>.html` is one held frame (`data-no-timeline`) at the image's final size, with the capture placed 1:1. `render.sh` renders it as a one-frame PNG sequence, so the capture is never resampled.
- **House look:** the demo's ground (`#0a0d14` with brand purple rising from the top left and a faint blue from the bottom right), 128 px of padding at 2x, and the capture in a card with 28 px corners, a soft drop shadow and a 2 px hairline. No window chrome. Use it for every new still, and don't mix framed and raw shots in one README section.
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
- `compositions/editor.html` holds the captures, the camera and the pointer; `keys.html` holds the ⌘S and ⌫ key caps. Each cut lands on the click or key that causes it.
- `encode.sh` renders a PNG sequence and encodes it with `webpanim.c` (libwebp, q88, a keyframe every 4-7 frames, mixed lossy/lossless), not with ffmpeg's `libwebp_anim`. ffmpeg's encoder can't set the keyframe interval, and its frames left faint copies of zoomed-in text on the dark editor after camera moves, even at `-q:v 100`.
- The clip ends on the window, still opaque, shrinking away, and the loop cuts to frame 0, the empty ground. A fade to the ground left a faint copy of the window at the loop seam. Fade nothing out to the dark ground: cut instead.
