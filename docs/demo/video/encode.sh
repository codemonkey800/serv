#!/usr/bin/env bash
# Renders the hero and encodes docs/images/demo.webp, then checks the result for ghosting.
#
#   docs/demo/video/encode.sh
#
# Uses the shared encoder, docs/demo/encode.sh: a lossless 24 fps PNG sequence, q81, a keyframe every 4-6 frames.
# That is the highest quality under the 3 MB budget that passes every gate of check-webp.sh; the edit clip's
# q88 with 4-7 is about 3.6 MB here, and lower qualities ghost. The settings were picked from one render, since
# renders vary a little from run to run, so the check at the end is what proves a given run clean.
#
# The clip is encoded to a temp file and moved to docs/images/demo.webp only when the check passes, so a
# failing run leaves the committed clip alone.
#
# OUT=file    writes there instead of docs/images/demo.webp.
# FRAMES=dir  keeps the rendered frames; REUSE=1 encodes the ones already there (see the shared script).
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${OUT:-$HERE/../../images/demo.webp}
WORK=$(mktemp -d /tmp/serv-demo-hero-encode.XXXXXX)
trap 'rm -rf "$WORK"' EXIT
export FRAMES=${FRAMES:-$WORK/frames}

"$HERE/../encode.sh" "$HERE" "$WORK/demo.webp" 81 4 6
"$HERE/../check-webp.sh" "$FRAMES" "$WORK/demo.webp"
mkdir -p "$(dirname "$OUT")"
mv "$WORK/demo.webp" "$OUT"
