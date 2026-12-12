#!/usr/bin/env bash
# Checks an animated WebP for ghosting by decoding it and diffing it against the frames it was encoded from.
#
#   docs/demo/check-webp.sh FRAMES_DIR CLIP.webp     # prints a report; exits 1 when a gate fails
#
# FRAMES_DIR holds the frame_*.png the clip was encoded from (a FRAMES= directory of docs/demo/encode.sh).
# The source is read through `encode.sh --rgba`, so it is the encoder's exact input. Needs a C compiler,
# libwebp (with the demux library) and ffmpeg. Read webpcheck.c for what the numbers mean.
#
# Gates:
#   hold frames, mask max            9 or less    a frame the source holds must not drift
#   hold frames, pixels over 3       under 500    in any one frame
#   loop seam, max                   5 or less    the last frame must match frame 0 where the source does
#   loop seam, pixels over 3         under 500
#   moving frames, max               reported only, a warning over 8
# plus the structure: canvas size, loop forever, total duration = source frames at 24 fps.
#
# Calibrated on the edit clip, which was accepted as clean in #96. Encoded from the frames of one render, it
# reads: hold max 9 (177 pixels over 3 in its worst frame), seam max 5 (355 pixels over 3), moving max 12. I
# first tried 4 and 4, and the edit clip failed both, so the thresholds are its own numbers: the gate means
# "no worse than the edit clip", not "bit exact". Old ghosting measured 14-20 with tens of thousands of
# pixels over 3, so the pixel-count gates are the strict ones.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
FPS=24
HOLD_MAX=9
HOLD_OVER3=500
SEAM_MAX=5
SEAM_OVER3=500
MOVING_WARN=8

[ $# -eq 2 ] || { echo "usage: check-webp.sh FRAMES_DIR CLIP.webp" >&2; exit 2; }
FRAMES=$(cd "$1" && pwd)
CLIP=$2
[ -f "$CLIP" ] || { echo "check-webp.sh: no such file: $CLIP" >&2; exit 2; }

WORK=$(mktemp -d /tmp/serv-demo-check.XXXXXX)
trap 'rm -rf "$WORK"' EXIT

cc -O2 -o "$WORK/webpcheck" "$HERE/webpcheck.c" -lwebpdemux -lwebp
SIZE=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0:s=x "$FRAMES/frame_000001.png")
W=1280
H=$(( ($(echo "$SIZE" | cut -dx -f2) * W * 2 + $(echo "$SIZE" | cut -dx -f1)) / (2 * $(echo "$SIZE" | cut -dx -f1)) ))

status=0
"$HERE/encode.sh" --rgba "$FRAMES" | "$WORK/webpcheck" "$W" "$H" "$FPS" "$CLIP" ${DECODED:+"$DECODED"} >"$WORK/rows.tsv" || status=$?
[ "$status" -le 1 ] || { echo "check-webp.sh: webpcheck failed" >&2; exit 2; }
[ "$status" -eq 0 ] || echo "check-webp.sh: structure gate FAILED" >&2

[ -n "${TSV:-}" ] && cp "$WORK/rows.tsv" "$TSV"

awk -F'\t' -v hold_max=$HOLD_MAX -v hold_over3=$HOLD_OVER3 -v seam_max=$SEAM_MAX -v seam_over3=$SEAM_OVER3 -v warn=$MOVING_WARN -v st=$status '
  function gate(name, value, limit, pass) {
    printf "%-28s %6s  (limit %s)  %s\n", name, value, limit, pass ? "pass" : "FAIL"
    if (!pass) failed = 1
  }
  $1 == "seam" { sm = $6; so = $7; spx = $5; next }
  { if ($4 == 1) { if ($6 > hm) { hm = $6; hf = $1 } if ($7 > ho) ho = $7; nh++ } else { if ($6 > mm) { mm = $6; mf = $1 } nm++ } }
  END {
    printf "source frames %d (%d holds, %d moving)\n", nh + nm, nh, nm
    gate("structure", st ? "bad" : "ok", "see above", !st)
    gate("hold frames, mask max", hm + 0, "<= " hold_max, hm <= hold_max)
    gate("hold frames, pixels over 3", ho + 0, "< " hold_over3, ho < hold_over3)
    gate("loop seam, max", sm + 0, "<= " seam_max, sm <= seam_max)
    gate("loop seam, pixels over 3", so + 0, "< " seam_over3, so < seam_over3)
    printf "%-28s %6d  (worst frame %s, %s)\n", "moving frames, mask max", mm, mf, (mm > warn ? "WARNING: over " warn : "ok")
    printf "worst hold frame: %s; seam mask pixels: %d\n", hf, spx
    exit failed || st
  }' "$WORK/rows.tsv"
