#!/usr/bin/env bash
# Shared encoder for the animated WebP demos: renders a HyperFrames project and encodes it with webpanim.c.
#
#   docs/demo/encode.sh PROJECT OUT.webp [QUALITY KMIN KMAX]   # defaults: 88 4 7
#   docs/demo/encode.sh --rgba FRAMES_DIR                      # raw 1280-wide RGBA frames on stdout
#
# PROJECT is a HyperFrames project directory (docs/demo/video, docs/demo/edit). It renders a lossless PNG
# sequence at 24 fps (an MP4's noise in the dark gradient costs bytes in every frame), scales it to 1280 wide
# and encodes it with webpanim.c: mixed lossy/lossless, a keyframe every KMIN..KMAX frames. Needs a C compiler,
# libwebp, ffmpeg and ffprobe.
#
# FRAMES=dir  reuse the frame_*.png in dir if it has any, otherwise render into it and keep it. Unset, the
#             frames go in a temp directory that is removed. Lets you try many settings from one render.
# HF=...      overrides the HyperFrames command (default: the pinned version).
#
# --rgba is the one home of the scale filter, so check-webp.sh diffs against the encoder's exact input.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
HF=${HF:-npx --yes hyperframes@0.10.14}
export HYPERFRAMES_NO_TELEMETRY=1
WIDTH=1280
FPS=24

die() { echo "encode.sh: $*" >&2; exit 1; }

# Writes RGBA frames from DIR to stdout, scaled to WIDTH wide.
rgba() {
  ffmpeg -loglevel error -framerate "$FPS" -i "$1/frame_%06d.png" \
    -vf "scale=$WIDTH:-2:flags=lanczos,format=rgba" -f rawvideo -
}

# Prints the height the frames in DIR have after scaling to WIDTH wide.
scaled_height() {
  local size w h
  size=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0:s=x "$1/frame_000001.png")
  w=${size%x*}
  h=${size#*x}
  echo $(( (h * WIDTH * 2 + w) / (2 * w) ))
}

if [ "${1:-}" = "--rgba" ]; then
  [ $# -eq 2 ] || die "usage: encode.sh --rgba FRAMES_DIR"
  [ -f "$2/frame_000001.png" ] || die "no frame_*.png in $2"
  rgba "$2"
  exit
fi

[ $# -eq 2 ] || [ $# -eq 5 ] || die "usage: encode.sh PROJECT OUT.webp [QUALITY KMIN KMAX]"
QUALITY=${3:-88}
KMIN=${4:-4}
KMAX=${5:-7}

# libwebp needs kmin >= kmax / 2 + 1 and kmax > kmin.
[ "$KMAX" -gt "$KMIN" ] || die "KMAX ($KMAX) must be greater than KMIN ($KMIN)"
[ "$KMIN" -ge $(( KMAX / 2 + 1 )) ] || die "KMIN ($KMIN) must be at least KMAX / 2 + 1 ($(( KMAX / 2 + 1 ))) for KMAX $KMAX"

PROJECT=$(cd "$1" && pwd)
OUT=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")

WORK=$(mktemp -d /tmp/serv-demo-encode.XXXXXX)
trap 'rm -rf "$WORK"' EXIT
if [ -n "${FRAMES:-}" ]; then
  mkdir -p "$FRAMES"
  FRAMES=$(cd "$FRAMES" && pwd)
else
  FRAMES=$WORK/frames
fi

cc -O2 -o "$WORK/webpanim" "$HERE/webpanim.c" -lwebpmux -lwebp
if [ -f "$FRAMES/frame_000001.png" ]; then
  echo "encode.sh: reusing the frames in $FRAMES" >&2
else
  (cd "$PROJECT" && $HF render --format png-sequence --fps "$FPS" --quality looks -o "$FRAMES" >/dev/null)
fi
HEIGHT=$(scaled_height "$FRAMES")
rgba "$FRAMES" | "$WORK/webpanim" "$WIDTH" "$HEIGHT" "$FPS" "$QUALITY" "$KMIN" "$KMAX" "$OUT"
ls -l "$OUT"
