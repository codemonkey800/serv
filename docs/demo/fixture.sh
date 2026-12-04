#!/usr/bin/env bash
# Builds the demo folder used for the README video and screenshots.
#
#   docs/demo/fixture.sh [OUT]      (default OUT: /tmp/serv-demo)
#
# OUT/Pictures   18 generated images (ffmpeg lavfi: gradients, mandelbrot, life, geq)
# OUT/Documents  one file per viewer: Markdown with Mermaid, Rust, CSV, JSON, PDF, video, audio
#
# Needs ffmpeg and a built serv (SERV, default target/release/serv). The PDF is printed by playwright-cli; it is skipped when that is missing.
# Everything is seeded, so a rebuild gives the same files.
set -euo pipefail

OUT=${1:-/tmp/serv-demo}
HERE=$(cd "$(dirname "$0")" && pwd)
SERV=${SERV:-$HERE/../../target/release/serv}
PIC="$OUT/Pictures"
DOC="$OUT/Documents"
mkdir -p "$PIC" "$DOC"

W=1600 H=1000
ff() { ffmpeg -hide_banner -loglevel error -y "$@"; }
still() { # still NAME LAVFI_SOURCE [EXTRA_FILTER]
  local name=$1 src=$2 vf=${3:-null}
  [[ -s "$PIC/$name" ]] && return
  ff -f lavfi -i "$src" -vf "$vf" -frames:v 1 -q:v 2 "$PIC/$name"
}
grad() { # grad NAME C0 C1 [C2] : a linear gradient across the frame
  local name=$1; shift
  local cs="" i=0
  for c in "$@"; do cs+="c$i=$c:"; i=$((i + 1)); done
  still "$name" "gradients=s=${W}x${H}:${cs}n=$#:x0=0:y0=0:x1=$W:y1=$H:speed=0:seed=1"
}
mandel() { # mandel NAME X Y SCALE [MAXITER]
  still "$1" "mandelbrot=s=${W}x${H}:start_x=$2:start_y=$3:start_scale=$4:end_scale=$4:maxiter=${5:-1024}:outer=normalized_iteration_count"
}

echo "Pictures -> $PIC"
grad aurora.jpg    0x0A0D14 0x38BDF8 0x7C3AED
grad dune.jpg      0xFFF3C4 0xF59E0B 0x7C2D12
grad dusk.jpg      0xF9A8D4 0xEC4899 0x312E81
grad fern.jpg      0x064E3B 0x4ADE80 0xECFCCB
grad glacier.jpg   0xF0F9FF 0x7DD3FC 0x0C4A6E
grad lagoon.jpg    0x5EEAD4 0x0F766E 0x134E4A
grad pastel.png    0x34D399 0xF9A8D4 0xFDE68A
grad sunset.jpg    0x1D4ED8 0xF97316 0xFDE047
mandel mandelbrot.jpg      -0.75      0       2.6   256
mandel seahorse-valley.jpg -0.7436447 0.131826 0.02 1024
mandel spiral.jpg          -0.7436447 0.131826 0.006 2048
mandel dendrite.jpg        -0.7436447 0.131826 0.012 2048
mandel filaments.jpg       -0.16      1.0405   0.05 1024
mandel tendril.jpg         -1.25066   0.02012  0.002 2048
still game-of-life.png "life=s=${W}x${H}:mold=10:ratio=0.08:seed=7:life_color=#93C5FD:death_color=#1E3A8A:mold_color=#1E40AF,trim=start_frame=40" "scale=$W:$H:flags=neighbor"
still life-night.png   "life=s=${W}x${H}:ratio=0.06:seed=3:life_color=#BAE6FD:death_color=#0A0D14,trim=start_frame=60" "scale=$W:$H:flags=neighbor"
still interference.jpg "nullsrc=s=${W}x${H}" "format=rgb24,geq=r='128+127*sin(hypot(X-1100,Y-450)/18)':g='128+127*sin(hypot(X-1100,Y-450)/18+2.1)':b='128+127*sin(hypot(X-1100,Y-450)/18+4.2)'"
still plasma.jpg       "nullsrc=s=${W}x${H}" "format=rgb24,geq=r='128+127*sin((X+Y)/60)*cos((X-Y)/90)':g='128+127*sin((X+Y)/60+2)*cos((X-Y)/90+1)':b='128+127*sin((X+Y)/60+4)*cos((X-Y)/90+2)'"

echo "Documents -> $DOC"
cp "$HERE/files/roadmap.md" "$HERE/files/server.rs" "$HERE/files/trips.csv" "$HERE/files/package.json" "$DOC/"
[[ -s "$DOC/mandelbrot-zoom.mp4" ]] || ff -f lavfi -i "mandelbrot=s=1280x720:end_pts=150:end_scale=0.05:rate=30" \
  -t 5 -c:v libx264 -pix_fmt yuv420p -crf 26 -movflags +faststart "$DOC/mandelbrot-zoom.mp4"
[[ -s "$DOC/chime.mp3" ]] || ff -f lavfi -i "sine=f=523:d=1.2,afade=t=out:st=0.2:d=1" -f lavfi -i "sine=f=784:d=1.6,adelay=300|300,afade=t=out:st=0.5:d=1.1" \
  -filter_complex "amix=inputs=2:duration=longest" -b:a 96k "$DOC/chime.mp3"
if [[ ! -s "$DOC/field-guide.pdf" ]]; then
  if command -v playwright-cli >/dev/null; then
    # playwright-cli blocks file:// URLs, so serv serves the page it prints.
    port_file=$(mktemp)
    "$SERV" -a 127.0.0.1 -p 0 --no-qr "$HERE/files" >"$port_file" 2>&1 &
    serv_pid=$!
    until grep -qo 'http://127.0.0.1:[0-9]*' "$port_file"; do sleep 0.1; done
    url=$(grep -o 'http://127.0.0.1:[0-9]*' "$port_file" | head -1)
    s=serv-fixture-pdf
    playwright-cli -s=$s open "$url/field-guide.html" >/dev/null
    playwright-cli -s=$s pdf --filename="$DOC/field-guide.pdf" >/dev/null
    playwright-cli -s=$s close >/dev/null
    kill $serv_pid; rm -f "$port_file"
  else
    echo "  playwright-cli not found: skipping field-guide.pdf" >&2
  fi
fi
echo "done"
