#!/usr/bin/env bash
# Captures the real app for the phone clip (docs/images/phone.webp): the banner and 2x shots of the mobile UI.
#
#   docs/demo/capture-phone.sh [OUT]     (default OUT: docs/demo/phone/assets/capture)
#
# Needs a built serv (SERV, default target/release/serv), the fixture (docs/demo/fixture.sh), playwright-cli and
# ffmpeg. With bwrap installed, the banner reads `/home/you/Pictures`, as in capture.sh.
#
#   banner.txt, qr.svg   `serv --write --auth you:pw ~/Pictures`: write mode on a network address needs a login
#   grid.png             the folder on a 390x844 touch screen, newest first
#   menu.png             the Upload button's touch menu
#   upload-1/2.png       Take photo: the camera's image.jpg uploading, throttled to 96 KB/s so the queue shows progress
#   done.png             the upload done, image.jpg first in the grid
#   taps.txt             where each tap lands, in CSS px of the 390x844 screen
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:-$HERE/phone/assets/capture}
FIXTURE=${FIXTURE:-/tmp/serv-demo}
SERV=${SERV:-$HERE/../../target/release/serv}
LAN=${LAN:-192.168.1.117}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
[[ -d "$FIXTURE/Pictures" ]] || "$HERE/fixture.sh" "$FIXTURE"

WORK=$(mktemp -d /tmp/serv-demo-phone-XXXX)
SHARE="$WORK/Pictures"
cp -r "$FIXTURE/Pictures" "$SHARE"
# Dated a day apart, so a newest-first grid opens on these six and the new photo lands first.
i=1
for f in spiral.jpg sunset.jpg seahorse-valley.jpg dusk.jpg interference.jpg lagoon.jpg; do touch -d "-$i days" "$SHARE/$f"; i=$((i + 1)); done
for f in "$SHARE"/*; do [[ -n $(find "$f" -mmin -60) ]] && { i=$((i + 1)); touch -d "-$i days" "$f"; }; done
# The camera's photo. iOS names every photo image.jpg.
ffmpeg -hide_banner -loglevel error -y -f lavfi \
  -i "mandelbrot=s=3024x2268:start_x=-0.10109636384562:start_y=0.95628651080914:start_scale=0.003:end_scale=0.003:maxiter=1024:outer=normalized_iteration_count:inner=period" \
  -vf "hue=h=150" -frames:v 1 -q:v 2 "$WORK/image.jpg"

# --- terminal banner -------------------------------------------------------
bin=$WORK/bin/serv && mkdir -p "$WORK/bin" && cp "$SERV" "$bin"
args="--write --auth you:pw -a $LAN -p 8080"
if command -v bwrap >/dev/null; then
  bwrap --dev-bind / / --tmpfs /home --bind "$SHARE" /home/you/Pictures \
    --bind "$WORK/bin" /home/you/.local/bin --setenv HOME /home/you --chdir /home/you \
    script -qc "timeout 1 /home/you/.local/bin/serv $args ~/Pictures" /dev/null >"$OUT/banner.raw" 2>&1 || true
else
  script -qc "timeout 1 $bin $args $SHARE" /dev/null >"$OUT/banner.raw" 2>&1 || true
fi
tr -d '\r' <"$OUT/banner.raw" >"$OUT/banner.txt" && rm "$OUT/banner.raw"
python3 "$HERE/qr-svg.py" "$OUT/banner.txt" "$OUT/qr.svg" >/dev/null
echo "banner -> $OUT/banner.txt, $OUT/qr.svg"

# --- the phone -------------------------------------------------------------
"$SERV" -a 127.0.0.1 -p 0 --no-qr -s --write --auth you:pw "$SHARE" >"$WORK/log" 2>&1 &
serv_pid=$!
S=serv-demo-phone
trap 'kill $serv_pid 2>/dev/null; playwright-cli -s=$S close >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
for _ in $(seq 50); do
  port=$(ss -ltnp 2>/dev/null | grep "pid=$serv_pid," | grep -o '127.0.0.1:[0-9]*' | cut -d: -f2 || true)
  [[ -n "$port" ]] && break; sleep 0.1
done
URL="http://127.0.0.1:$port"

cd "$WORK"   # playwright-cli writes .playwright-cli/ into the current folder
P() { playwright-cli -s=$S "$@" >/dev/null; }
# R prints what a run-code returns (a JSON string on the line after "### Result").
R() {
  playwright-cli -s=$S run-code "$1" >"$WORK/rc.out"
  grep -q '^### Result' "$WORK/rc.out" || { cat "$WORK/rc.out" >&2; return 1; }
  sed -n '/^### Result/{n;p;q}' "$WORK/rc.out" | python3 -c 'import json,sys; print(json.loads(sys.stdin.read()))'
}
shot() { sleep "${2:-0.6}"; P screenshot --hires --filename="$OUT/$1.png"; echo "  $1.png"; }

# playwright-phone.json: 390x844 at 2x with touch (pointer: coarse), dark theme, reduced motion, the login.
P open --config="$HERE/playwright-phone.json" "$URL/"
P eval "() => { localStorage.setItem('serv:view', 'grid'); localStorage.setItem('serv:sort', JSON.stringify({ key: 'mtime', dir: 'desc', foldersFirst: true })) }"
P reload
shot grid 2.0

# Each tap is a real touch tap; taps.txt records where it landed for the composition's tap dot.
R "async page => {
  const c = async (sel) => { const b = await page.locator(sel).boundingBox(); return [Math.round(b.x + b.width / 2), Math.round(b.y + b.height / 2)]; };
  const fab = await c('button.fab');
  await page.tap('button.fab');
  await page.locator('.upmenu').waitFor();
  const photo = await c('.upmenu .mi:nth-child(2)');
  return 'fab ' + fab.join(' ') + '\nphoto ' + photo.join(' ');
}" >"$OUT/taps.txt"
shot menu 0.6

# Take photo opens the camera input (playwright-cli holds the file chooser), and the camera hands back image.jpg.
P run-code "async page => {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Network.enable');
  await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: 96 * 1024 });
  await page.tap('.upmenu .mi:nth-child(2)');
}"
P upload "$WORK/image.jpg"
at() { # at PERCENT NAME: shoot once the queue's total progress reaches PERCENT
  P run-code "async page => {
    await page.waitForFunction((p) => +(document.querySelector('.q-total')?.getAttribute('aria-valuenow') ?? 0) >= p, $1);
    await page.screenshot({ path: '$OUT/$2.png' });
  }"
}
at 15 upload-1
at 65 upload-2
R "async page => {
  await page.waitForFunction(() => document.querySelector('.q-i')?.dataset.status === 'done');
  await page.locator('[role=option][data-path=\"/image.jpg\"]').waitFor();
  await page.waitForTimeout(1500);
  await page.screenshot({ path: '$OUT/done.png' });
  const b = await page.locator('[role=option]').first().boundingBox();
  return 'card ' + [b.x, b.y, b.width, b.height].map(Math.round).join(' ');
}" >>"$OUT/taps.txt"
echo "  upload-1.png upload-2.png done.png"
cat "$OUT/taps.txt"
echo "done -> $OUT"
