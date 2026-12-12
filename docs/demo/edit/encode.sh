#!/usr/bin/env bash
# Renders the clip and encodes docs/images/edit.webp and its still fallback, docs/images/edit.png.
#
#   docs/demo/edit/encode.sh
#
# Renders a lossless PNG sequence at 24 fps (an MP4's noise in the dark gradient costs bytes in every frame),
# then encodes it with webpanim.c: q88, a keyframe every 4-7 frames, mixed lossy/lossless. Needs a C compiler
# and libwebp. The still is the conflict bar at 7.8 s.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
IMAGES=$HERE/../../images
HF=${HF:-npx --yes hyperframes@0.10.14}
WORK=$(mktemp -d /tmp/serv-demo-edit-encode.XXXXXX)
trap 'rm -rf "$WORK"' EXIT

cc -O2 -o "$WORK/webpanim" "$HERE/webpanim.c" -lwebpmux -lwebp
(cd "$HERE" && $HF render --format png-sequence --fps 24 --quality looks -o "$WORK/frames" >/dev/null)
ffmpeg -loglevel error -framerate 24 -i "$WORK/frames/frame_%06d.png" -vf "scale=1280:-1:flags=lanczos,format=rgba" -f rawvideo - |
  "$WORK/webpanim" 1280 720 24 88 4 7 "$IMAGES/edit.webp"
cp "$WORK/frames/frame_000188.png" "$IMAGES/edit.png"   # 7.8 s
ls -l "$IMAGES/edit.webp" "$IMAGES/edit.png"
