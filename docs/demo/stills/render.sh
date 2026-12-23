#!/usr/bin/env bash
# Renders each still in compositions/ to docs/images/<name>.png.
#
#   docs/demo/stills/render.sh [NAME...]     (default: every composition)
#
# Each composition is one held frame (data-no-timeline) at the image's final pixel size, with the 2x capture
# from ../capture-stills.sh placed 1:1. Rendered as a one-frame PNG sequence, so the PNG is never resampled.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGES=$HERE/../../images
HF=${HF:-npx --yes hyperframes@0.10.36}
cd "$HERE"
names=("$@")
[[ ${#names[@]} -gt 0 ]] || names=($(ls compositions/*.html | xargs -n1 basename | sed 's/\.html$//'))
for n in "${names[@]}"; do
  [[ "$n" != terminal ]] || python3 fill-terminal.py
  tmp=$(mktemp -d)
  $HF render -c "compositions/$n.html" --format png-sequence -o "$tmp" >/dev/null
  cp "$tmp/frame_000001.png" "$IMAGES/$n.png" && rm -rf "$tmp"
  command -v oxipng >/dev/null && oxipng -q -o 4 --strip safe "$IMAGES/$n.png"
  echo "  $(file -b "$IMAGES/$n.png" | cut -d, -f2) -> docs/images/$n.png"
done
