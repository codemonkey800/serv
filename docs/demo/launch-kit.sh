#!/usr/bin/env bash
# Builds the "Launch kit" folder used for the file browser and viewer stills.
#
#   docs/demo/launch-kit.sh [OUT]      (default OUT: /tmp/serv-launch-kit)
#
# The text files are committed in docs/demo/launch-kit/. The rest is generated here: the photos (the same
# ffmpeg images as fixture.sh), seahorse-valley.jpg with EXIF data, the videos, the music, the sales CSV,
# the fonts and the PDF report. OUT is deleted and rebuilt, so only a folder this script made is accepted.
#
# Needs ffmpeg, python3, playwright-cli and a built serv (SERV, default target/release/serv).
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
SRC="$HERE/launch-kit"
OUT=${1:-/tmp/serv-launch-kit}
SERV=${SERV:-$HERE/../../target/release/serv}
MARK=.serv-launch-kit

if [[ -e "$OUT" && ! -e "$OUT.$MARK" ]]; then
  echo "launch-kit.sh: $OUT exists and this script did not make it" >&2
  exit 1
fi
rm -rf "$OUT"
mkdir -p "$OUT"/{data,docs,fonts,music,photos,src,videos}
: >"$OUT.$MARK"
OUT=$(cd "$OUT" && pwd)

WORK=$(mktemp -d /tmp/serv-launch-kit-build.XXXXXX)
serv_pid=
S=serv-launch-kit
trap '[[ -n "$serv_pid" ]] && kill "$serv_pid" 2>/dev/null; rm -rf "$WORK"' EXIT
ff() { ffmpeg -hide_banner -loglevel error -y "$@"; }

echo "Launch kit -> $OUT"
cp "$SRC/README.md" "$OUT/"
cp "$SRC/config.json" "$SRC/regions.csv" "$OUT/data/"
cp "$SRC/architecture.md" "$SRC/launch-notes.md" "$OUT/docs/"
cp "$SRC"/src/*.rs "$OUT/src/"
cp "$HERE"/video/assets/fonts/* "$OUT/fonts/"
python3 "$SRC/make-data.py" csv "$OUT/data/sales-2026.csv"

# photos: fixture.sh's images, with a larger seahorse-valley that carries EXIF data.
"$HERE/fixture.sh" "$WORK/fixture" >/dev/null
cp "$WORK/fixture/Pictures/"* "$OUT/photos/"
ff -f lavfi -i "mandelbrot=s=1600x1067:start_x=-0.7436447:start_y=0.131826:start_scale=0.01:end_scale=0.01:maxiter=2048:outer=normalized_iteration_count" \
  -frames:v 1 -q:v 1 "$OUT/photos/seahorse-valley.jpg"
python3 "$SRC/make-data.py" exif "$OUT/photos/seahorse-valley.jpg"

# videos: a 20 s zoom padded to a constant 7.9 Mbit/s (19 MB), its subtitles, and a short teaser.
ff -f lavfi -i "mandelbrot=s=1920x1080:rate=30:end_pts=600:end_scale=0.03" -t 20 -c:v libx264 -pix_fmt yuv420p \
  -b:v 7900k -minrate 7900k -maxrate 7900k -bufsize 7900k -x264-params nal-hrd=cbr -movflags +faststart \
  "$OUT/videos/mandelbrot-zoom.mp4"
cp "$SRC/mandelbrot-zoom.vtt" "$OUT/videos/"
ff -f lavfi -i "mandelbrot=s=1280x720:rate=30:end_pts=150:end_scale=0.3" -t 5 -c:v libx264 -pix_fmt yuv420p \
  -b:v 1600k -minrate 1600k -maxrate 1600k -bufsize 1600k -x264-params nal-hrd=cbr -movflags +faststart \
  "$OUT/videos/teaser.mp4"

# music: four 30 s tones at 64 kbit/s (235 KB each).
i=0
for name in "Morning Light:262:392" "Tidal:220:330" "Night Drive:196:294" "Static Bloom:247:370"; do
  IFS=: read -r title low high <<<"$name"
  i=$((i + 1))
  ff -f lavfi -i "sine=f=$low:d=30" -f lavfi -i "sine=f=$high:d=30" -filter_complex "amix=inputs=2" \
    -ar 44100 -ac 1 -b:a 64k "$OUT/music/0$i - $title.mp3"
done

# The report: playwright-cli blocks file:// URLs, so serv serves the page it prints.
cp "$SRC/q3-report.html" "$WORK/"
"$SERV" -a 127.0.0.1 -p 0 --no-qr "$WORK" >"$WORK/serv.log" 2>&1 &
serv_pid=$!
until grep -qo 'http://127.0.0.1:[0-9]*' "$WORK/serv.log"; do sleep 0.1; done
url=$(grep -o 'http://127.0.0.1:[0-9]*' "$WORK/serv.log" | head -1)
(
  cd "$WORK"
  playwright-cli -s=$S open "$url/q3-report.html" >/dev/null
  playwright-cli -s=$S pdf --filename="$OUT/docs/q3-report.pdf" >/dev/null
  playwright-cli -s=$S close >/dev/null
)
[[ -s "$OUT/docs/q3-report.pdf" ]] || { echo "launch-kit.sh: no PDF was printed" >&2; exit 1; }
echo "done"
