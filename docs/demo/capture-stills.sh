#!/usr/bin/env bash
# Captures the real app for the README stills, at 2x. Most captures are finished in docs/demo/stills/; the
# browser, menu and viewer ones are shown raw, so they go straight to docs/images/ (IMAGES).
#
#   docs/demo/capture-stills.sh [OUT]    (default OUT: docs/demo/stills/assets/capture)
#   ONLY=search docs/demo/capture-stills.sh      (one shot; default: all of them)
#   ONLY=kit docs/demo/capture-stills.sh         (every Launch kit shot: the browser, menu and viewer ones)
#
# Needs a built serv (SERV, default target/release/serv), the fixture (docs/demo/fixture.sh), the Launch kit
# (docs/demo/launch-kit.sh, both built when missing) and playwright-cli.
#
#   browser-list-dark.png, browser-grid-dark.png   the Launch kit's root in list view and photos/ in grid view,
#                      in write mode, so the header has its New folder, New file, New paste and Upload buttons.
#   context-menu.png   a file's menu, opened with a right-click in src/ in list view, in write mode.
#   selection-bar.jpg  four photos selected in photos/ in grid view, in write mode, so the bar has every action.
#   viewer-*.png       one viewer each, on a Launch kit file. See the kit shots below for each one's state.
#   write-upload.png   write mode in the light theme, with four uploads in the queue. Uploads are throttled
#                      to 64 KB/s with the DevTools protocol, so the queue shows real progress mid-flight.
#   search.png         the search palette in the light theme, with a name, a size filter and a date filter.
#   terminal.txt, terminal-qr.svg   the banner of `serv --live-reload dist`. It runs in its own user, mount and
#                      network namespaces (unshare, bwrap, a veth pair at 192.168.1.42), so the output is real
#                      but shows no path or address of this machine. stills/render.sh puts it in the still.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
IMAGES=${IMAGES:-$(cd "$HERE/../images" && pwd)}
OUT=${1:-$HERE/stills/assets/capture}
FIXTURE=${FIXTURE:-/tmp/serv-demo}
SERV=${SERV:-$HERE/../../target/release/serv}
KIT=${KIT:-/tmp/serv-launch-kit}
ONLY=${ONLY:-}
KIT_SHOTS="browser-list-dark browser-grid-dark context-menu selection-bar viewer-image viewer-video viewer-markdown viewer-code viewer-csv viewer-pdf viewer-json viewer-audio"
case " write-upload search terminal kit $KIT_SHOTS " in
  *" ${ONLY:-kit} "*) ;;
  *) echo "no such shot: $ONLY" >&2; exit 2 ;;
esac
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
want() { [[ -z "$ONLY" || "$ONLY" == "$1" || ( "$ONLY" == kit && " $KIT_SHOTS " == *" $1 "* ) ]]; }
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
S=${S:-serv-demo-stills}   # playwright-cli session name; set it to run several shots at once
serv_pid=
trap 'cd /; [[ -n "$serv_pid" ]] && kill "$serv_pid" 2>/dev/null; for s in $S $S-sans $S-light; do playwright-cli -s=$s close >/dev/null 2>&1 || true; done; rm -rf "$WORK"; rm -f "$log"' EXIT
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
# --- the Launch kit: browser, menu and viewer stills ----------------------------
wanted_kit=
for n in $KIT_SHOTS; do if want "$n"; then wanted_kit=1; fi; done
if [[ -n "$wanted_kit" ]]; then
[[ -f "$KIT/README.md" ]] || "$HERE/launch-kit.sh" "$KIT"
# Fresh, equal ages, so every capture reads the same "3 min ago".
age() { find "$KIT" -exec touch -h -d "-${1:-3} min" {} +; }

# playwright-cli reports a failed step in its output and still exits 0, so look for the error.
B() {
  local out status=0
  out=$(playwright-cli -s=$session "$@" 2>&1) || status=$?
  if [[ $status != 0 || "$out" == *"### Error"* ]]; then printf '%s\n' "$out" >&2; return 1; fi
}
js() { B run-code "async page => { $1 }"; }
open() { # open SESSION CONFIG WIDTH HEIGHT [FONTCONFIG_FILE]
  session=$1
  # The browser takes FONTCONFIG_FILE from the environment it is opened in.
  if [[ -n "${5:-}" ]]; then FONTCONFIG_FILE=$5 B open --config="$HERE/$2" about:blank; else B open --config="$HERE/$2" about:blank; fi
  B resize "$3" "$4"
}
view() { # view PATH: opens a viewer and waits for it to settle
  B goto "$URL/$1?view"
  sleep 1.5
}
grab() { # grab NAME [SETTLE_SECONDS]: the raw capture is the finished still
  sleep "${2:-0.8}"
  B mousemove 700 4   # a bare spot in the header
  B screenshot --hires --filename="$WORK/$1.png"
  case $1 in
    browser-grid-dark | selection-bar | viewer-image | viewer-video)   # photographic, so JPEG
      ffmpeg -loglevel error -y -i "$WORK/$1.png" -q:v 3 "$IMAGES/$1.jpg"
      echo "  $IMAGES/$1.jpg" ;;
    *)
      cp "$WORK/$1.png" "$IMAGES/$1.png"
      echo "  $IMAGES/$1.png" ;;
  esac
}

age
serve "$KIT" --write

# The grid is shown in the browser's default font, which matches the demo clip.
if want browser-grid-dark; then
  open "$S" playwright.json 1280 760
  age 1
  B goto "$URL/photos/"
  sleep 1
  js "await page.click('[aria-label=\"Grid view\"]')"
  grab browser-grid-dark 2.5
  # The view choice is stored in the browser; the list shot needs the default back.
  js "await page.click('[aria-label=\"List view\"]')"
  age
fi

# The rest use a sans-serif, as a desktop browser shows the UI.
sans="$HERE/fonts-sans.conf"

open "$S-sans" playwright.json 1280 620 "$sans"
if want browser-list-dark; then
  B goto "$URL/"
  sleep 1.5
  # Scroll until music is the first row, under the column headings, with the README panel below.
  js "await page.evaluate(() => {
      const leaf = t => [...document.querySelectorAll('body *')].find(e => !e.children.length && e.textContent.trim() === t);
      const row = leaf('music'), head = leaf('Name') ?? leaf('Size');
      let s = row.parentElement;
      while (s && !(s.scrollHeight > s.clientHeight && /auto|scroll/.test(getComputedStyle(s).overflowY))) s = s.parentElement;
      (s ?? document.scrollingElement).scrollTop += 3 * 42;
    })"
  grab browser-list-dark
fi

if want context-menu; then   # smaller than the other shots, so the menu's text stays readable in the docs
  B resize 1024 680
  B goto "$URL/src/"
  sleep 1.5
  js "await page.locator('[role=option]', { hasText: 'main.rs' }).click({ button: 'right', position: { x: 240, y: 20 } });
    await page.getByRole('menu').waitFor()"
  grab context-menu
fi

if want selection-bar; then
  B resize 1024 560
  B goto "$URL/photos/"
  sleep 1
  js "await page.click('[aria-label=\"Grid view\"]');
    for (const name of ['aurora.jpg', 'dendrite.jpg', 'dusk.jpg', 'fern.jpg'])
      await page.locator('[role=option]', { hasText: name }).click({ modifiers: ['ControlOrMeta'] });
    await page.getByRole('toolbar', { name: 'Selection' }).getByText('4 selected').waitFor()"
  grab selection-bar 2.5
  js "await page.keyboard.press('Escape'); await page.click('[aria-label=\"List view\"]')"
fi

B resize 1280 760
serve "$KIT"   # the viewers are shot without write mode

if want viewer-image; then   # the details panel open
  view photos/seahorse-valley.jpg
  js "await page.click('[aria-label=\"Photo info\"]')"
  grab viewer-image
fi
if want viewer-code; then
  view src/safe_path.rs
  grab viewer-code
fi
if want viewer-json; then
  view data/config.json
  grab viewer-json
fi
if want viewer-audio; then   # paused at 0:11
  view "music/03%20-%20Night%20Drive.mp3"
  js "await page.evaluate(async () => { const a = document.querySelector('audio'); a.pause(); a.currentTime = 11; await new Promise(r => a.addEventListener('seeked', r, { once: true })); a.pause(); })"
  grab viewer-audio
fi

open "$S-light" playwright-light.json 1280 760 "$sans"
if want viewer-video; then   # paused at 9.3 s, with the subtitle and the native controls
  view videos/mandelbrot-zoom.mp4
  # Turn the subtitles on from the CC menu; the .vtt file names no language, so they start off.
  js "await page.click('button[aria-label=\"Subtitles\"]'); await page.locator('[role=menuitemradio]').nth(1).click()"
  js "await page.evaluate(async () => { const v = document.querySelector('video'); v.pause(); v.currentTime = 9.3; await new Promise(r => v.addEventListener('seeked', r, { once: true })); v.pause(); })"
  grab viewer-video 1.5
fi
if want viewer-markdown; then   # scrolled to the Mermaid diagram
  view docs/architecture.md
  sleep 1.5
  js "await page.evaluate(() => {
    const h = [...document.querySelectorAll('h2')].find(e => e.textContent.includes('How a request flows'));
    let s = h.parentElement;
    while (s && !(s.scrollHeight > s.clientHeight && /auto|scroll/.test(getComputedStyle(s).overflowY))) s = s.parentElement;
    const r = h.getBoundingClientRect();
    s.scrollTop += r.top + r.height / 2 - s.getBoundingClientRect().top - 112;
  })"
  grab viewer-markdown
fi
if want viewer-csv; then   # filtered to one product, the filter still focused
  view data/sales-2026.csv
  js "await page.click('[aria-label=\"Filter rows\"]'); await page.keyboard.type('Lumen')"
  grab viewer-csv
fi
if want viewer-pdf; then   # page 2 at 100%
  view docs/q3-report.pdf
  js "const zoom = () => page.textContent('[data-zoom]').then(t => parseInt(t));
    for (let i = 0; i < 12 && await zoom() > 100; i++) await page.click('[aria-label=\"Zoom out\"]');
    if (await zoom() !== 100) throw new Error('zoom is ' + await zoom());
    await page.fill('[aria-label=\"Page\"]', '2'); await page.press('[aria-label=\"Page\"]', 'Enter');
    await page.waitForTimeout(1000);
    await page.evaluate(() => { document.activeElement.blur(); document.querySelector('.pscroll').scrollTop += 79; })"
  grab viewer-pdf 1.5
fi
fi
echo "done -> $OUT"
