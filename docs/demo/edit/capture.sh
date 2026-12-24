#!/usr/bin/env bash
# Captures the real app for the edit-in-place clip (docs/images/edit.webp): one 2x screenshot per UI state,
# plus the on-screen positions the cursor needs (targets.json).
#
#   docs/demo/edit/capture.sh [OUT]     (default OUT: docs/demo/edit/assets/capture)
#
# Needs a built serv (SERV, default target/release/serv), the fixture (docs/demo/fixture.sh) and playwright-cli.
# serv runs with --allow-edit on a copy of the fixture's Documents/, so the fixture itself is never changed.
#
#   view, view-hover          server.rs in the code viewer; the pointer on Edit
#   edit                      after clicking Edit
#   sel, type-1 .. type-7     double-click "ok", then type "healthy" one key at a time
#   saved                     after mod+S, with the Saved toast
#   caret, backspace          click after "/healthz", Backspace (the file changes on disk before this edit)
#   conflict, conflict-hover  mod+S again: the conflict bar; the pointer on Overwrite
#   overwritten               after clicking Overwrite
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:-$HERE/assets/capture}
FIXTURE=${FIXTURE:-/tmp/serv-demo}
SERV=${SERV:-$HERE/../../../target/release/serv}
mkdir -p "$OUT"
[[ -d "$FIXTURE/Documents" ]] || "$HERE/../fixture.sh" "$FIXTURE"

WORK=$(mktemp -d /tmp/serv-demo-edit-capture.XXXXXX)
mkdir -p "$WORK/share"
cp -r "$FIXTURE/Documents" "$WORK/share/"
FILE="$WORK/share/Documents/server.rs"
touch -d '-2 hours' "$WORK/share/Documents"/*

log=$(mktemp)
"$SERV" -a 127.0.0.1 -p 0 --no-qr -s --allow-edit "$WORK/share" >"$log" 2>&1 &
serv_pid=$!
S=serv-demo-edit
trap 'kill $serv_pid 2>/dev/null; playwright-cli -s=$S close >/dev/null 2>&1 || true; rm -rf "$WORK" "$log"' EXIT
for _ in $(seq 50); do
  port=$(ss -ltnp 2>/dev/null | grep "pid=$serv_pid," | grep -o '127.0.0.1:[0-9]*' | cut -d: -f2 || true)
  [[ -n "$port" ]] && break; sleep 0.1
done
URL="http://127.0.0.1:$port"

# playwright-cli writes its session files to the working directory: keep them out of the repo.
cd "$WORK"
# playwright-cli reports a failed step in its output and still exits 0, so look for the error.
P() {
  local out status=0
  out=$(playwright-cli -s=$S "$@" 2>&1) || status=$?
  if [[ $status != 0 || "$out" == *"### Error"* ]]; then printf '%s\n' "$out" >&2; return 1; fi
}
park() { P mousemove 1118 628; }   # a spot that hovers nothing
shot() { # shot NAME [SETTLE_SECONDS]
  sleep "${2:-0.4}"
  P screenshot --hires --filename="$OUT/$1.png"
  echo "  $1.png"
}
# Prints the CSS-pixel centre of a JS expression's element as "x y".
center() {
  playwright-cli -s=$S eval "() => { const r = ($1).getBoundingClientRect(); return Math.round(r.x + r.width / 2) + ' ' + Math.round(r.y + r.height / 2) }" |
    sed -n 2p | tr -d '"'
}
# Prints the CSS-pixel position of character INDEX in the editor's textarea, measured with a mirror div.
char_at() {
  playwright-cli -s=$S eval "() => {
    const t = document.querySelector('textarea.field'), cs = getComputedStyle(t), m = document.createElement('div');
    for (const p of ['font', 'letterSpacing', 'tabSize', 'padding', 'border', 'boxSizing', 'lineHeight']) m.style[p] = cs[p];
    Object.assign(m.style, { position: 'absolute', visibility: 'hidden', whiteSpace: 'pre', width: cs.width });
    const i = $1, s = document.createElement('span');
    m.textContent = t.value.slice(0, i); s.textContent = t.value[i] || '.'; m.append(s); document.body.append(m);
    const r = t.getBoundingClientRect();
    const x = r.x + s.offsetLeft - t.scrollLeft, y = r.y + s.offsetTop - t.scrollTop + s.offsetHeight / 2;
    m.remove(); return Math.round(x) + ' ' + Math.round(y);
  }" | sed -n 2p | tr -d '"'
}

P open --config="$HERE/../playwright.json" "$URL/Documents/server.rs?view"
sleep 1.2
park; shot view 0.6
read -r ex ey < <(center "document.querySelector('[aria-label=\"Edit file\"]')")
P mousemove "$ex" "$ey"; shot view-hover 0.3
P mousedown; P mouseup
park; shot edit 0.6

# Double-click the "ok" on the /healthz line to select it, then type over it.
ok=$(playwright-cli -s=$S eval "() => document.querySelector('textarea.field').value.indexOf('\"ok\"') + 1" | sed -n 2p)
read -r ox oy < <(char_at "$ok")
read -r ox2 _ < <(char_at "$((ok + 2))")
okx=$(( (ox + ox2) / 2 ))
P mousemove "$okx" "$oy"; P run-code "async page => { await page.mouse.dblclick($okx, $oy) }"
park; shot sel
word=healthy
for i in $(seq ${#word}); do P press "${word:i-1:1}"; shot "type-$i" 0.15; done
P press Control+s
shot saved 0.3

# Wait out the toast, then change the file on disk behind the editor's back.
sleep 3.2
sed -i 's/Serving {root}/Listening: {root}/' "$FILE"
z=$(playwright-cli -s=$S eval "() => document.querySelector('textarea.field').value.indexOf('/healthz') + 8" | sed -n 2p)
read -r zx zy < <(char_at "$z")
P run-code "async page => { await page.mouse.click($zx, $zy) }"
park; shot caret 0.3
P press Backspace; shot backspace 0.2
P press Control+s; shot conflict 0.6
read -r wx wy < <(center "[...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'Overwrite')")
P mousemove "$wx" "$wy"; shot conflict-hover 0.3
P mousedown; P mouseup
park; shot overwritten 0.3

cat >"$OUT/targets.json" <<EOF
{ "edit": [$ex, $ey], "ok": [$okx, $oy], "afterZ": [$zx, $zy], "overwrite": [$wx, $wy] }
EOF
echo "  targets.json: $(cat "$OUT/targets.json")"
echo "on disk: $(sed -n 9p "$FILE" | sed 's/^ *//') / $(sed -n 13p "$FILE" | sed 's/^ *//')"
echo "done -> $OUT"
