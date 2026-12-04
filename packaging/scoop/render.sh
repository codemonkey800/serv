#!/usr/bin/env bash
# Render the Scoop manifest for a release.
#
# Usage: render.sh <version> <outfile> [--base-url URL] [--extract-dir DIR]
#
#   --base-url     where the release assets (and their .sha256 files) are read
#                  from. Defaults to the GitHub release for v<version>. May be
#                  an https:// URL or a file:// URL / plain directory.
#   --extract-dir  top-level folder inside the zip, if the archive has one.
#                  The zips are flat today, so this is normally omitted.
#
# The `url` fields in the manifest always point at the GitHub release; the
# base URL only controls where hashes are read from.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_url="https://github.com/codemonkey800/serv"

usage() {
  echo "usage: render.sh <version> <outfile> [--base-url URL] [--extract-dir DIR]" >&2
  exit 2
}

[ $# -ge 2 ] || usage
version="${1#v}"
outfile="$2"
shift 2

release_url="$repo_url/releases/download/v$version"
base_url="$release_url"
extract_dir=""
while [ $# -gt 0 ]; do
  case "$1" in
    --base-url) [ $# -ge 2 ] || usage; base_url="${2%/}"; shift 2 ;;
    --extract-dir) [ $# -ge 2 ] || usage; extract_dir="${2%/}"; shift 2 ;;
    *) usage ;;
  esac
done

fetch() {
  case "$1" in
    file://*) cat "${1#file://}" ;;
    http://* | https://*) curl -sSfL "$1" ;;
    *) cat "$1" ;;
  esac
}

# First whitespace-separated field of the .sha256 file, validated as 64 hex.
hash_of() {
  local asset="$1" line
  line="$(fetch "$base_url/$asset.sha256")"
  line="${line%%[[:space:]]*}"
  if ! [[ "$line" =~ ^[0-9a-fA-F]{64}$ ]]; then
    echo "render.sh: bad sha256 in $base_url/$asset.sha256" >&2
    exit 1
  fi
  printf '%s' "$line" | tr 'A-F' 'a-f'
}

a64="serv-cli-x86_64-pc-windows-msvc.zip"
aarm="serv-cli-aarch64-pc-windows-msvc.zip"
h64="$(hash_of "$a64")"
harm="$(hash_of "$aarm")"

bin="serv.exe"
if [ -n "$extract_dir" ]; then
  bin="$extract_dir/serv.exe"
fi

jq_filter='.'
if [ -n "$extract_dir" ]; then
  jq_filter='. + {extract_dir: $dir}'
fi

sed \
  -e "s|@VERSION@|$version|g" \
  -e "s|@URL_64@|$release_url/$a64|g" \
  -e "s|@HASH_64@|$h64|g" \
  -e "s|@URL_ARM64@|$release_url/$aarm|g" \
  -e "s|@HASH_ARM64@|$harm|g" \
  -e "s|@BIN@|$bin|g" \
  "$here/serv-cli.json.tmpl" | jq --arg dir "$extract_dir" "$jq_filter" >"$outfile"
