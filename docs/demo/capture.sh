#!/usr/bin/env bash
# Captures the real app for the README demo video: the terminal banner and one 2x screenshot per UI state.
#
#   docs/demo/capture.sh [OUT]       (default OUT: docs/demo/video/assets/capture)
#   S=name docs/demo/capture.sh      (playwright-cli session name, default serv-demo-capture)
#
# Builds the fixture first (docs/demo/fixture.sh) when it is missing. Needs a built serv
# (SERV, default target/release/serv) and playwright-cli. With bwrap installed, the banner is
# captured with HOME=/home/you, so it reads `serv ~/Pictures` and `Root: /home/you/Pictures`.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:-$HERE/video/assets/capture}
FIXTURE=${FIXTURE:-/tmp/serv-demo}
SERV=${SERV:-$HERE/../../target/release/serv}
LAN=${LAN:-192.168.1.117}             # address shown in the banner (and in its QR code)
S=${S:-serv-demo-capture}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
[[ -d "$FIXTURE/Pictures" ]] || "$HERE/fixture.sh" "$FIXTURE"
find "$FIXTURE" -exec touch -h -d "-3 hours" {} +   # every capture reads the same age

# --- terminal banner -------------------------------------------------------
# A pty makes serv print the QR code; binding one address keeps the banner to one URL.
bin=$(mktemp -d)/serv && cp "$SERV" "$bin"
if command -v bwrap >/dev/null; then
  bwrap --dev-bind / / --tmpfs /home --bind "$FIXTURE/Pictures" /home/you/Pictures \
    --bind "$(dirname "$bin")" /home/you/.local/bin --setenv HOME /home/you --chdir /home/you \
    script -qc "timeout 1 /home/you/.local/bin/serv -a $LAN -p 8080 ~/Pictures" /dev/null >"$OUT/banner.raw" 2>&1 || true
else
  script -qc "timeout 1 $bin -a $LAN -p 8080 $FIXTURE/Pictures" /dev/null >"$OUT/banner.raw" 2>&1 || true
fi
tr -d '\r' <"$OUT/banner.raw" >"$OUT/banner.txt" && rm "$OUT/banner.raw"
python3 "$HERE/qr-svg.py" "$OUT/banner.txt" "$OUT/qr.svg" >/dev/null
echo "banner -> $OUT/banner.txt, $OUT/qr.svg"

# --- browser states --------------------------------------------------------
# playwright-cli writes .playwright-cli/ into its working directory, so run it from a temp one.
WORK=$(mktemp -d)
log=$(mktemp)
serv_pid=
trap '[[ -n "$serv_pid" ]] && kill "$serv_pid" 2>/dev/null; playwright-cli -s=$S close >/dev/null 2>&1 || true; rm -rf "$WORK"; rm -f "$log"' EXIT
cd "$WORK"
"$SERV" -a 127.0.0.1 -p 0 --no-qr -s "$FIXTURE" >"$log" 2>&1 &
serv_pid=$!
# -s hides the banner, so read the port from the socket table.
for _ in $(seq 50); do
  port=$(ss -ltnp 2>/dev/null | grep "pid=$serv_pid," | grep -o '127.0.0.1:[0-9]*' | cut -d: -f2 || true)
  [[ -n "$port" ]] && break; sleep 0.1
done
URL="http://127.0.0.1:$port"

# playwright-cli reports a failed step in its output and still exits 0, so look for the error.
P() {
  local out status=0
  out=$(playwright-cli -s=$S "$@" 2>&1) || status=$?
  if [[ $status != 0 || "$out" == *"### Error"* ]]; then printf '%s\n' "$out" >&2; return 1; fi
}
shot() { # shot NAME [SETTLE_SECONDS]
  sleep "${2:-0.6}"
  P mousemove 1118 628   # park the pointer where it hovers nothing
  P screenshot --hires --filename="$OUT/$1.png"
  echo "  $1.png"
}

# playwright.json sets the 1120x630 viewport at 2x, the dark theme and reduced motion.
P open --config="$HERE/playwright.json" "$URL/Pictures/"
sleep 0.8
P eval "document.querySelector('[aria-label=\"Grid view\"]').click()"
shot grid 2.0

P press /
shot search-0 0.4
P type s;  shot search-1 0.3
P type p;  shot search-2 0.3
P type i;  shot search-3 0.3
P press Enter
shot view-spiral 1.5
P press ArrowLeft; shot view-seahorse 1.2
P press ArrowLeft; shot view-plasma 1.2

P goto "$URL/Documents/roadmap.md?view";   shot doc-markdown 2.0
P goto "$URL/Documents/server.rs?view";    shot doc-code 1.2
P goto "$URL/Documents/field-guide.pdf?view"
sleep 2
P eval "() => { for (const l of ['Fit page', 'Invert pages']) document.querySelector('[aria-label=\"' + l + '\"]').click() }"
shot doc-pdf 1.5
P goto "$URL/Documents/trips.csv?view";    shot doc-csv 1.2
echo "done -> $OUT"
