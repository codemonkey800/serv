#!/usr/bin/env bash
# Captures the real app for the README stills, at 2x. Each capture is finished in docs/demo/stills/.
#
#   docs/demo/capture-stills.sh [OUT]    (default OUT: docs/demo/stills/assets/capture)
#
# Needs a built serv (SERV, default target/release/serv), the fixture (docs/demo/fixture.sh) and playwright-cli.
#
#   write-upload.png   write mode in the light theme, with four uploads in the queue. Uploads are throttled
#                      to 64 KB/s with the DevTools protocol, so the queue shows real progress mid-flight.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:-$HERE/stills/assets/capture}
FIXTURE=${FIXTURE:-/tmp/serv-demo}
SERV=${SERV:-$HERE/../../target/release/serv}
mkdir -p "$OUT"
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

log=$(mktemp)
"$SERV" -a 127.0.0.1 -p 0 --no-qr -s --write "$WORK/share" >"$log" 2>&1 &
serv_pid=$!
S=serv-demo-stills
trap 'kill $serv_pid 2>/dev/null; playwright-cli -s=$S close >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
for _ in $(seq 50); do
  port=$(ss -ltnp 2>/dev/null | grep "pid=$serv_pid," | grep -o '127.0.0.1:[0-9]*' | cut -d: -f2 || true)
  [[ -n "$port" ]] && break; sleep 0.1
done
URL="http://127.0.0.1:$port"

P() { playwright-cli -s=$S "$@" >/dev/null; }
shot() { # shot NAME [SETTLE_SECONDS]
  sleep "${2:-0.6}"
  P mousemove 1438 808   # park the pointer where it hovers nothing
  P screenshot --hires --filename="$OUT/$1.png"
  echo "  $1.png"
}

# --- write-upload: light theme, 1440x810 -------------------------------------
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
echo "done -> $OUT"
