#!/usr/bin/env bash
# Renders the clip and encodes docs/images/edit.webp and its still fallback, docs/images/edit.png.
#
#   docs/demo/edit/encode.sh
#
# Uses the shared encoder, docs/demo/encode.sh: a lossless 24 fps PNG sequence, q88, a keyframe every 4-7
# frames. The still is the conflict bar at 7.8 s. IMAGES=dir writes there instead of docs/images, and
# FRAMES=dir keeps the rendered frames (see the shared script).
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
IMAGES=${IMAGES:-$HERE/../../images}
WORK=$(mktemp -d /tmp/serv-demo-edit-encode.XXXXXX)
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$IMAGES"
export FRAMES=${FRAMES:-$WORK/frames}

"$HERE/../encode.sh" "$HERE" "$IMAGES/edit.webp" 88 4 7
cp "$FRAMES/frame_000188.png" "$IMAGES/edit.png"   # 7.8 s
ls -l "$IMAGES/edit.webp" "$IMAGES/edit.png"
