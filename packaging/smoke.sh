#!/usr/bin/env bash
# Smoke test: the binary runs and embeds the real web UI.
# Usage: packaging/smoke.sh <path-to-serv>
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "usage: $0 <path-to-serv>" >&2
  exit 2
fi
bin="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"

tmp="$(mktemp -d)"
pid=""
cleanup() {
  if [[ -n "$pid" ]]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -rf "$tmp"
}
trap cleanup EXIT

fail() { echo "smoke: FAIL: $*" >&2; exit 1; }

version="$("$bin" --version)" || fail "--version exited non-zero"
[[ -n "$version" ]] || fail "--version printed nothing"
echo "smoke: $version"

completions="$("$bin" --completions bash)" || fail "--completions bash exited non-zero"
[[ -n "$completions" ]] || fail "--completions bash printed nothing"
manpage="$("$bin" --manpage)" || fail "--manpage exited non-zero"
[[ -n "$manpage" ]] || fail "--manpage printed nothing"
echo "smoke: completions and man page OK"

mkdir "$tmp/root"
"$bin" -a 127.0.0.1 -p 0 "$tmp/root" >"$tmp/out.log" 2>&1 </dev/null &
pid=$!

port=""
for _ in $(seq 1 100); do
  port="$(sed -n 's|^ *Local: *http://127\.0\.0\.1:\([0-9]*\).*|\1|p' "$tmp/out.log" | head -n1)"
  [[ -n "$port" ]] && break
  kill -0 "$pid" 2>/dev/null || { cat "$tmp/out.log" >&2; fail "server exited before printing its banner"; }
  sleep 0.1
done
[[ -n "$port" ]] || { cat "$tmp/out.log" >&2; fail "no port in banner"; }
base="http://127.0.0.1:$port"
echo "smoke: server on $base"

curl -sS --max-time 10 -o "$tmp/index.html" "$base/__serv/assets/index.html" \
  || fail "could not fetch index.html"
# The raw shell uses relative asset URLs (Vite base './'), resolved against /__serv/assets/.
grep -q 'immutable/' "$tmp/index.html" \
  || fail "index.html does not reference immutable/ assets (placeholder UI?)"

rel="$(grep -o 'immutable/[^"'"'"' )<>]*' "$tmp/index.html" | head -n1)"
[[ -n "$rel" ]] || fail "no immutable asset URL found"
asset="/__serv/assets/$rel"
code="$(curl -sS --max-time 10 -o /dev/null -w '%{http_code}' "$base$asset")" \
  || fail "could not fetch $asset"
[[ "$code" == 200 ]] || fail "GET $asset returned HTTP $code"

echo "smoke: OK ($asset -> 200)"
