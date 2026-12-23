#!/usr/bin/env bash
# Captures the real app for the README stills, at 2x. Each capture is finished in docs/demo/stills/.
#
#   docs/demo/capture-stills.sh [OUT]    (default OUT: docs/demo/stills/assets/capture)
#   ONLY=search docs/demo/capture-stills.sh      (one shot; default: all of them)
#
# Needs a built serv (SERV, default target/release/serv), the fixture (docs/demo/fixture.sh) and playwright-cli.
#
#   write-upload.png   write mode in the light theme, with four uploads in the queue. Uploads are throttled
#                      to 64 KB/s with the DevTools protocol, so the queue shows real progress mid-flight.
#   search.png         the search palette in the light theme, with a name, a size filter and a date filter.
#   terminal.txt, terminal-qr.svg   the banner of `serv --live-reload dist`. It runs in its own user, mount and
#                      network namespaces (unshare, bwrap, a veth pair at 192.168.1.42), so the output is real
#                      but shows no path or address of this machine. stills/render.sh puts it in the still.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:-$HERE/stills/assets/capture}
FIXTURE=${FIXTURE:-/tmp/serv-demo}
SERV=${SERV:-$HERE/../../target/release/serv}
ONLY=${ONLY:-}
case "$ONLY" in ""|write-upload|search|terminal) ;; *) echo "no such shot: $ONLY" >&2; exit 2 ;; esac
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
want() { [[ -z "$ONLY" || "$ONLY" == "$1" ]]; }
[[ -d "$FIXTURE/Documents" ]] || "$HERE/fixture.sh" "$FIXTURE"
DOC="$FIXTURE/Documents"

# --- a writable share and the files to upload, rebuilt each run -------------
WORK=$(mktemp -d)
SHARE="$WORK/share/docs" STAGE="$WORK/stage"
mkdir -p "$SHARE" "$STAGE"
cp "$DOC/roadmap.md" "$DOC/server.rs" "$DOC/trips.csv" "$DOC/field-guide.pdf" "$SHARE/"
touch -d '-5 min' "$SHARE"/*
touch -d '-2 hours' "$SHARE/field-guide.pdf"
cp "$DOC/roadmap.md" "$STAGE/meeting-notes.md"             # small: done by the time of the shot
cp "$DOC/mandelbrot-zoom.mp4" "$STAGE/launch-video.mp4"
python3 - "$STAGE" <<'EOF'
import random, sys
rnd = random.Random(42)
with open(f"{sys.argv[1]}/budget.csv", "w") as f:
    f.write("date,team,item,amount\n")
    for i in range(9000):
        f.write(f"2026-{1 + i % 12:02d}-{1 + i % 28:02d},{rnd.choice(['web','infra','design','ops'])},item-{i},{rnd.randint(10, 9999)}.{rnd.randint(0, 99):02d}\n")
with open(f"{sys.argv[1]}/photos-2026.zip", "wb") as f:
    f.write(rnd.randbytes(1_200_000))
EOF

# --- the search shot's folder: the fixture, dated so results show different ages -------------
FIND="$WORK/find"
mkdir -p "$FIND"
cp -r "$FIXTURE/Pictures" "$FIXTURE/Documents" "$FIND/"
find "$FIND" -type f -exec touch -d '-40 days' {} +
touch -d '-3 hours' "$FIND/Documents/mandelbrot-zoom.mp4"
touch -d '-2 days' "$FIND/Pictures/mandelbrot.jpg"

log=$(mktemp)
S=serv-demo-stills
serv_pid=
trap 'cd /; [[ -n "$serv_pid" ]] && kill "$serv_pid" 2>/dev/null; playwright-cli -s=$S close >/dev/null 2>&1 || true; rm -rf "$WORK"; rm -f "$log"' EXIT
serve() { # serve DIR [FLAG...]: (re)starts serv on DIR and sets URL
  local root=$1 port=; shift
  if [[ -n "$serv_pid" ]]; then kill "$serv_pid"; wait "$serv_pid" 2>/dev/null || true; fi
  "$SERV" -a 127.0.0.1 -p 0 --no-qr -s "$@" "$root" >"$log" 2>&1 &
  serv_pid=$!
  for _ in $(seq 50); do
    port=$(ss -ltnp 2>/dev/null | grep "pid=$serv_pid," | grep -o '127.0.0.1:[0-9]*' | cut -d: -f2 || true)
    [[ -n "$port" ]] && break; sleep 0.1
  done
  URL="http://127.0.0.1:$port"
}
cd "$WORK"   # playwright-cli writes .playwright-cli/ into the current folder

P() { playwright-cli -s=$S "$@" >/dev/null; }
shot() { # shot NAME [SETTLE_SECONDS] [PARK_X PARK_Y]
  sleep "${2:-0.6}"
  P mousemove "${3:-1438}" "${4:-808}"   # park the pointer where it hovers nothing
  P screenshot --hires --filename="$OUT/$1.png"
  echo "  $1.png"
}

# --- write-upload: light theme, 1440x810 -------------------------------------
if want write-upload; then
serve "$WORK/share" --write
P open --config="$HERE/playwright-light.json" "$URL/docs/"
sleep 1
P run-code "async page => {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Network.enable');
  await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: 64 * 1024 });
  await page.locator('input[data-upload-input]').setInputFiles([
    '$STAGE/meeting-notes.md', '$STAGE/photos-2026.zip', '$STAGE/budget.csv', '$STAGE/launch-video.mp4',
  ]);
}"
shot write-upload 4
fi

# --- search: light theme, 1280x600 -------------------------------------------
if want search; then
serve "$FIND"
P open --config="$HERE/playwright-light.json" "$URL/"
P resize 1280 600   # shorter than the config's viewport, so the palette fills the shot; still 2x
sleep 1
P press /
P type 'mand size:>100kb newer:7d'
shot search 1.5 1278 598
fi

# --- terminal: the startup banner ----------------------------------------------
if want terminal; then
mkdir -p "$WORK/site/dist" "$WORK/bin"
cp "$SERV" "$WORK/bin/serv"
unshare -rn bash -euc '
  ip link set lo up
  ip link add lan0 type veth peer name lan1
  ip addr add 192.168.1.42/24 dev lan0
  ip link set lan0 up; ip link set lan1 up
  ip route add default via 192.168.1.1
  # A pty makes serv print the QR code. timeout ends serv, so script exits non-zero.
  bwrap --dev-bind / / --tmpfs /home --bind "$1/site" /home/you/projects/site --bind "$1/bin" /home/you/.local/bin \
    --setenv HOME /home/you --chdir /home/you/projects/site \
    script -qc "timeout 1 /home/you/.local/bin/serv --live-reload dist" /dev/null || true
' _ "$WORK" | tr -d '\r' >"$OUT/terminal.txt"
grep -q 'Network: .*192\.168\.1\.42' "$OUT/terminal.txt" || { echo "no banner:" >&2; cat "$OUT/terminal.txt" >&2; exit 1; }
python3 "$HERE/qr-svg.py" "$OUT/terminal.txt" "$OUT/terminal-qr.svg" >/dev/null
echo "  terminal.txt terminal-qr.svg"
fi
echo "done -> $OUT"
