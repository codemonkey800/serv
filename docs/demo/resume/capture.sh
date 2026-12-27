#!/usr/bin/env bash
# Captures the real app for the resumable-upload clip: one upload whose connection drops halfway,
# filmed as 2x screenshots and assembled into assets/capture/upload.mp4 (real time, 30 fps).
#
#   docs/demo/resume/capture.sh [OUT]   (default OUT: docs/demo/resume/assets/capture)
#
# Needs a built serv (SERV, default target/release/serv), the fixture (docs/demo/fixture.sh),
# playwright-cli, ffmpeg and python3. KEEP=1 keeps the temp dir (frames, serv log) for debugging.
#
# The drop is real: once the server holds about 45% of the file, serv is killed (the open PATCH
# fails and the row shows "Resuming…") and the page is taken offline with the DevTools protocol.
# serv comes back on the same port, the page goes online, and the sender asks HEAD for the offset
# and sends the rest. cues.json records when each of those happened in the video, plus the
# Upload-Offset of every PATCH, which shows the second one starting at the byte the server held.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
DEMO=$(cd "$HERE/.." && pwd)
OUT=${1:-$HERE/assets/capture}
FIXTURE=${FIXTURE:-/tmp/serv-demo}
SERV=${SERV:-$DEMO/../../target/release/serv}
RATE=${RATE:-420}            # upload throttle, KB/s
mkdir -p "$OUT"
[[ -d "$FIXTURE/Documents" ]] || "$DEMO/fixture.sh" "$FIXTURE"
DOC="$FIXTURE/Documents"

# --- a writable share and the file to upload, rebuilt each run -------------
WORK=$(mktemp -d /tmp/serv-demo-resume-XXXXXX)
SHARE="$WORK/share/docs" STAGE="$WORK/stage" FRAMES="$WORK/frames"
mkdir -p "$SHARE" "$STAGE" "$FRAMES"
cp "$DOC/roadmap.md" "$DOC/server.rs" "$DOC/trips.csv" "$DOC/field-guide.pdf" "$SHARE/"
touch -d '-5 min' "$SHARE"/*
touch -d '-2 hours' "$SHARE/field-guide.pdf"
cp "$DOC/mandelbrot-zoom.mp4" "$STAGE/launch-video.mp4"
SIZE=$(stat -c %s "$STAGE/launch-video.mp4")

S=serv-demo-resume
serv_pid=
start_serv() { # start_serv PORT
  "$SERV" -a 127.0.0.1 -p "$1" --no-qr -s --write "$WORK/share" >>"$WORK/serv.log" 2>&1 &
  serv_pid=$!
}
cleanup() {
  [[ -n "$serv_pid" ]] && kill "$serv_pid" 2>/dev/null
  playwright-cli -s=$S close >/dev/null 2>&1 || true
  [[ -n "${KEEP:-}" ]] || rm -rf "$WORK"
}
trap cleanup EXIT
cd "$WORK"   # playwright-cli writes its .playwright-cli/ logs here

start_serv 0
for _ in $(seq 50); do
  port=$(ss -ltnp 2>/dev/null | grep "pid=$serv_pid," | grep -o '127.0.0.1:[0-9]*' | cut -d: -f2 || true)
  [[ -n "$port" ]] && break; sleep 0.1
done
URL="http://127.0.0.1:$port"

P() { playwright-cli -s=$S "$@"; }
# playwright.json sets the 1120x630 viewport at 2x, the dark theme and reduced motion.
P open --config="$DEMO/playwright.json" "$URL/docs/" >/dev/null
sleep 1.5
P mousemove 1118 628 >/dev/null

# --- the drop, run beside the page: kill serv once it holds ~45%, restart it 2 s later ---------
(
  while :; do
    part=$(find "$SHARE" -maxdepth 1 -name '.serv-upload-*.part' -printf '%s\n' 2>/dev/null | head -1)
    [[ -n "$part" && "$part" -ge $((SIZE * 45 / 100)) ]] && break
    sleep 0.02
  done
  kill -KILL "$serv_pid"   # SIGTERM would let the open PATCH finish (serv drains requests on shutdown)
  while kill -0 "$serv_pid" 2>/dev/null; do sleep 0.02; done
  echo "dropped at $part bytes" >"$WORK/drop.txt"
  sleep 2
  start_serv "$port"
  echo "$serv_pid" >"$WORK/serv2.pid"
) &
dropper=$!

# --- film it: 2x screenshots as fast as they come, with the events on the same clock ----------
P run-code "async page => {
  const t0 = Date.now(), frames = [], cues = {}, patches = [];
  const now = () => (Date.now() - t0) / 1000;
  let n = 0;
  const shot = async () => {
    const t = now();
    await page.screenshot({ path: '$FRAMES/' + String(n).padStart(5, '0') + '.png' });
    frames.push(t); n++;
  };
  const shoot = async (secs, until) => {
    const end = now() + secs;
    while (now() < end) { await shot(); if (until && await until()) return true; }
    return false;
  };
  page.on('request', r => { if (r.method() === 'PATCH' || r.method() === 'HEAD')
    patches.push({ t: now(), method: r.method(), offset: r.headers()['upload-offset'] ?? null }); });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Network.enable');
  const net = (offline) => cdp.send('Network.emulateNetworkConditions',
    { offline, latency: 0, downloadThroughput: -1, uploadThroughput: offline ? -1 : $RATE * 1024 });
  await net(false);
  const resuming = () => page.locator('.q-i[data-resuming]').count().then(c => c > 0);
  const rowText = () => page.locator('.q-i .qs').first().textContent();

  await shoot(1.0);
  // Click the real Upload button. The native file chooser it would open is suppressed (it would
  // stall playwright-cli); the file goes straight onto the same input the button opens.
  await page.evaluate(() => { const c = HTMLInputElement.prototype.click;
    HTMLInputElement.prototype.click = function () { if (this.type !== 'file') c.call(this); }; });
  await page.getByRole('button', { name: 'Upload', exact: true }).click();
  cues.click = now();
  await page.locator('input[data-upload-input]').setInputFiles('$STAGE/launch-video.mp4');
  await page.mouse.move(1118, 628);
  // Upload until serv is killed and the row says Resuming…
  if (!await shoot(15, resuming)) throw new Error('the upload never dropped');
  cues.resuming = now();
  cues.resumingText = await rowText();
  await net(true);
  cues.offline = now();
  await shoot(3.2);
  cues.offlineText = await rowText();
  await net(false);   // the online event wakes the sender at once
  cues.online = now();
  const done = () => page.locator('.q-i[data-status=done]').count().then(c => c > 0);
  if (!await shoot(15, done)) throw new Error('the upload never finished');
  cues.done = now();
  await shoot(2.5);
  cues.end = now();
  return JSON.stringify({ frames, cues, patches });
}" >"$WORK/run.txt"
if grep -q "### Error" "$WORK/run.txt"; then cat "$WORK/run.txt" >&2; kill $dropper 2>/dev/null || true; exit 1; fi
wait $dropper || true
serv_pid=$(cat "$WORK/serv2.pid" 2>/dev/null || echo "$serv_pid")

# --- assemble: each frame lasts until the next, resampled to 30 fps --------------------------
python3 - "$WORK/run.txt" "$FRAMES" "$OUT" "$SIZE" "$(cat "$WORK/drop.txt")" <<'EOF'
import json, sys
run, frames, out, size, drop = sys.argv[1:]
line = next(l for l in open(run) if l.startswith('"') or l.startswith('{'))
data = json.loads(json.loads(line) if line.startswith('"') else line)
ts = data["frames"]
with open(f"{frames}/list.txt", "w") as f:
    for i, t in enumerate(ts):
        f.write(f"file '{frames}/{i:05d}.png'\n")
        f.write(f"duration {(ts[i + 1] if i + 1 < len(ts) else data['cues']['end']) - t:.4f}\n")
    f.write(f"file '{frames}/{len(ts) - 1:05d}.png'\n")
# Video time 0 is the first frame.
cues = {k: (round(v - ts[0], 3) if isinstance(v, float) else v) for k, v in data["cues"].items()}
for p in data["patches"]:
    p["t"] = round(p["t"] - ts[0], 3)
json.dump({"size": int(size), "drop": drop, "frames": len(ts), "cues": cues, "requests": data["patches"]},
          open(f"{out}/cues.json", "w"), indent=2)
print(json.dumps(cues, indent=2)); print(data["patches"])
EOF
cp "$FRAMES/00000.png" "$OUT/open.png"   # the opening state, lossless, for the loop seam
ffmpeg -loglevel error -y -f concat -safe 0 -i "$FRAMES/list.txt" -vf "fps=30,format=yuv420p" \
  -c:v libx264 -preset slow -crf 10 -tune stillimage -movflags +faststart "$OUT/upload.mp4"
cmp "$STAGE/launch-video.mp4" "$SHARE/launch-video.mp4" && echo "uploaded file is byte-identical"
echo "done -> $OUT/upload.mp4, open.png, cues.json"
