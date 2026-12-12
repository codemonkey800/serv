#!/usr/bin/env bash
# Shared encoder for the animated WebP demos: renders a HyperFrames project and encodes it with webpanim.c.
#
#   docs/demo/encode.sh PROJECT OUT.webp [QUALITY KMIN KMAX]   # defaults: 88 4 7
#   docs/demo/encode.sh --rgba FRAMES_DIR                      # raw 1280-wide RGBA frames on stdout
#   docs/demo/encode.sh --size FRAMES_DIR                      # prints WxH of those frames, e.g. 1280x720
#
# PROJECT is a HyperFrames project directory (docs/demo/video, docs/demo/edit). It renders a lossless PNG
# sequence at 24 fps (an MP4's noise in the dark gradient costs bytes in every frame), scales it to 1280 wide
# and encodes it with webpanim.c: mixed lossy/lossless, a keyframe every KMIN..KMAX frames. Needs a C compiler,
# libwebp, ffmpeg and ffprobe.
#
# FRAMES=dir  render into dir and keep the frames (any frame_*.png already there is deleted first, nothing else).
#             Unset, the frames go in a temp directory that is removed.
# REUSE=1     with FRAMES=dir, skip the render and encode the frame_*.png already in dir (if it has none, render).
#             Lets you try many settings from one render. The frames are not checked against the composition,
#             so after editing it, or an interrupted render, leave REUSE unset.
# HF=...      overrides the HyperFrames command (default: the pinned version).
#
# --rgba and --size are the one home of the scale filter, so check-webp.sh diffs against the encoder's exact input.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
HF=${HF:-npx --yes hyperframes@0.10.14}
export HYPERFRAMES_NO_TELEMETRY=1
WIDTH=1280
FPS=24

die() { echo "encode.sh: $*" >&2; exit 1; }

SCALE="scale=$WIDTH:-1:flags=lanczos,format=rgba"

# Writes RGBA frames from DIR to stdout, scaled to WIDTH wide.
rgba() {
  ffmpeg -loglevel error -framerate "$FPS" -i "$1/frame_%06d.png" -vf "$SCALE" -f rawvideo -
}

# Prints the WxH the frames in DIR have after the scale filter, by asking ffmpeg to scale the first one.
scaled_size() {
  ffmpeg -loglevel error -i "$1/frame_000001.png" -vf "$SCALE" -frames:v 1 -c:v rawvideo -f nut - |
    ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0:s=x -
}

case "${1:-}" in
  --rgba|--size)
    [ $# -eq 2 ] || die "usage: encode.sh $1 FRAMES_DIR"
    [ -f "$2/frame_000001.png" ] || die "no frame_*.png in $2"
    if [ "$1" = "--rgba" ]; then rgba "$2"; else scaled_size "$2"; fi
    exit
    ;;
esac

[ $# -eq 2 ] || [ $# -eq 5 ] || die "usage: encode.sh PROJECT OUT.webp [QUALITY KMIN KMAX]"
QUALITY=${3:-88}
KMIN=${4:-4}
KMAX=${5:-7}

# We require kmax > kmin and kmin >= kmax / 2 + 1; libwebp would clamp other values silently, which would hide a typo.
[ "$KMAX" -gt "$KMIN" ] || die "KMAX ($KMAX) must be greater than KMIN ($KMIN)"
[ "$KMIN" -ge $(( KMAX / 2 + 1 )) ] || die "KMIN ($KMIN) must be at least KMAX / 2 + 1 ($(( KMAX / 2 + 1 ))) for KMAX $KMAX"

PROJECT=$(cd "$1" && pwd)
OUT=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")

WORK=$(mktemp -d /tmp/serv-demo-encode.XXXXXX)
trap 'rm -rf "$WORK"' EXIT
FRAMES=${FRAMES:-$WORK/frames}
mkdir -p "$FRAMES"
FRAMES=$(cd "$FRAMES" && pwd)

cc -O2 -o "$WORK/webpanim" "$HERE/webpanim.c" -lwebpmux -lwebp
if [ "${REUSE:-}" = 1 ] && [ -f "$FRAMES/frame_000001.png" ]; then
  echo "encode.sh: REUSE=1, encoding the frames already in $FRAMES" >&2
else
  # Drop stale frames (a longer earlier render would leave extra ones); touch nothing else in the directory.
  find "$FRAMES" -maxdepth 1 -type f -name 'frame_*.png' -delete
  (cd "$PROJECT" && $HF render --format png-sequence --fps "$FPS" --quality looks -o "$FRAMES" >/dev/null)
fi
SIZE=$(scaled_size "$FRAMES")
rgba "$FRAMES" | "$WORK/webpanim" "${SIZE%x*}" "${SIZE#*x}" "$FPS" "$QUALITY" "$KMIN" "$KMAX" "$OUT"
ls -l "$OUT"
