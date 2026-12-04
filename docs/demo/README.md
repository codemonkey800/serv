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
