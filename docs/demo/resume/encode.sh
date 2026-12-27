#!/usr/bin/env bash
# Renders the clip, encodes docs/images/resume.webp and its still fallback, docs/images/resume.png, and checks
# the clip for ghosting. Both files are written only when the check passes.
#
#   docs/demo/resume/encode.sh
#
# Uses the shared encoder, docs/demo/encode.sh: a lossless 24 fps PNG sequence, q92, a keyframe every 4-7
# frames. The still is the dropped connection at 4.5 s. IMAGES=dir writes there instead of docs/images, and
# FRAMES=dir keeps the rendered frames (REUSE=1 encodes the ones already there; see the shared script).
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
IMAGES=${IMAGES:-$HERE/../../images}
WORK=$(mktemp -d /tmp/serv-demo-resume-encode.XXXXXX)
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$IMAGES"
export FRAMES=${FRAMES:-$WORK/frames}

"$HERE/../encode.sh" "$HERE" "$WORK/resume.webp" 92 4 7
"$HERE/../check-webp.sh" "$FRAMES" "$WORK/resume.webp"
ffmpeg -loglevel error -y -i "$FRAMES/frame_000109.png" -vf "scale=1280:-1:flags=lanczos" -frames:v 1 "$WORK/resume.png"   # 4.5 s
mv "$WORK/resume.webp" "$WORK/resume.png" "$IMAGES/"
ls -l "$IMAGES/resume.webp" "$IMAGES/resume.png"
