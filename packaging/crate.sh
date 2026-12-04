#!/usr/bin/env bash
# Checks (and optionally publishes) the crates.io package.
# Usage: packaging/crate.sh <check|publish> [extra cargo args]
set -euo pipefail

mode="${1:-}"
case "$mode" in
  check | publish) shift ;;
  *) echo "usage: $0 <check|publish> [extra cargo args]" >&2; exit 2 ;;
esac

cd "$(dirname "${BASH_SOURCE[0]}")/.."
root="$PWD"

if [[ -n "$(git status --porcelain)" ]]; then
  if [[ "$mode" == check && "${SERV_CRATE_ALLOW_DIRTY:-}" == 1 ]]; then
    echo "warning: working tree is dirty (SERV_CRATE_ALLOW_DIRTY=1)" >&2
  else
    echo "error: working tree is not clean; commit or stash first" >&2
    git status --porcelain >&2
    exit 1
  fi
fi

pnpm --dir web install --frozen-lockfile
pnpm --dir web run build

# Cargo's verify step builds the unpacked crate. A pnpm stub that fails proves it never calls pnpm.
stub="$(mktemp -d)"
trap 'rm -rf "$stub"' EXIT
printf '#!/bin/sh\necho "pnpm must not run while building the packaged crate" >&2\nexit 1\n' >"$stub/pnpm"
chmod +x "$stub/pnpm"
PATH="$stub:$PATH" cargo package --locked --allow-dirty

list="$(cargo package --list --allow-dirty)"
fail() { echo "error: $*" >&2; exit 1; }
grep -qx 'web/dist/index.html' <<<"$list" || fail "package lacks web/dist/index.html"
grep -q '^web/dist/immutable/' <<<"$list" || fail "package has no web/dist/immutable/ file"
if bad="$(grep -E '^(web/src|tests|docs|examples)/' <<<"$list")"; then
  fail "package contains files that should be excluded:"$'\n'"$bad"
fi

version="$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["packages"][0]["version"])')"
crate="$root/target/package/serv-cli-$version.crate"
[[ -f "$crate" ]] || fail "missing $crate"
size="$(stat -c %s "$crate")"
(( size < 10 * 1024 * 1024 )) || fail ".crate is $size bytes, over crates.io's 10 MB limit"

if [[ "$mode" == publish ]]; then
  cargo publish --locked --allow-dirty "$@"
fi

echo "serv-cli $version: $mode ok, $(wc -l <<<"$list" | tr -d ' ') files, .crate $size bytes"
