#!/usr/bin/env bash
# Renders the clip, encodes docs/images/edit.webp and its still fallback, docs/images/edit.png, and checks the
# clip for ghosting. Both files are written only when the check passes.
#
#   docs/demo/edit/encode.sh
#
# Uses the shared encoder, docs/demo/encode.sh: a lossless 24 fps PNG sequence, q88, a keyframe every 4-7
# frames. The still is the conflict bar at 7.8 s. IMAGES=dir writes there instead of docs/images, and
# FRAMES=dir keeps the rendered frames (REUSE=1 encodes the ones already there; see the shared script).
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
IMAGES=${IMAGES:-$HERE/../../images}
WORK=$(mktemp -d /tmp/serv-demo-edit-encode.XXXXXX)
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$IMAGES"
export FRAMES=${FRAMES:-$WORK/frames}

"$HERE/../encode.sh" "$HERE" "$WORK/edit.webp" 88 4 7
"$HERE/../check-webp.sh" "$FRAMES" "$WORK/edit.webp"
mv "$WORK/edit.webp" "$IMAGES/edit.webp"
cp "$FRAMES/frame_000188.png" "$IMAGES/edit.png"   # 7.8 s
ls -l "$IMAGES/edit.webp" "$IMAGES/edit.png"
