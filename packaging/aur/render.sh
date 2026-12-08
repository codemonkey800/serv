#!/usr/bin/env bash
# Renders a complete AUR PKGBUILD for a release.
# Usage: packaging/aur/render.sh <pkgname> <version> <outdir> [--base-url URL]
#   pkgname   serv-cli-bin | serv-cli
#   version   release version without the leading "v", e.g. 0.1.0
#   --base-url  where the release assets and their .sha256 files live
#               (default: https://github.com/codemonkey800/serv/releases/download/v<version>)
# serv-cli-bin: render it from a checkout of the release tag. The unit's checksum is taken
# from this checkout, but the PKGBUILD downloads the unit from GitHub at that tag, so the
# two only agree on the tag. --base-url file://... only redirects the release assets: a local
# test needs the tag to exist on GitHub, or a hand-edited unit source in the PKGBUILD.
set -euo pipefail

usage() { echo "usage: $0 <pkgname> <version> <outdir> [--base-url URL]" >&2; exit 2; }

[[ $# -ge 3 ]] || usage
pkg="$1" version="$2" outdir="$3"
shift 3
base_url="https://github.com/codemonkey800/serv/releases/download/v${version}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --base-url) [[ $# -ge 2 ]] || usage; base_url="$2"; shift 2 ;;
    *) usage ;;
  esac
done
base_url="${base_url%/}"

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
template="$here/$pkg/PKGBUILD.in"
[[ -f "$template" ]] || { echo "unknown package: $pkg" >&2; exit 2; }
[[ "$version" =~ ^[0-9]+(\.[0-9]+)*([-+][0-9A-Za-z.-]+)?$ ]] || { echo "bad version: $version" >&2; exit 2; }

# Other AUR packages that provide /usr/bin/serv (AUR RPC, by=provides, checked 2026-12-03):
# only serv-bin (xonixx/serv). Add names here if more appear.
conflicts_extra=" 'serv-bin'"

# pkgver may not contain hyphens.
pkgver="${version//-/_}"

sha_of() {
  local asset="$1" line
  line="$(curl -fsSL "$base_url/$asset.sha256")" || { echo "cannot fetch $base_url/$asset.sha256" >&2; exit 1; }
  line="${line%%[[:space:]]*}"
  [[ "$line" =~ ^[0-9a-f]{64}$ ]] || { echo "bad checksum in $asset.sha256" >&2; exit 1; }
  printf '%s' "$line"
}

declare -A sums=()
case "$pkg" in
  serv-cli-bin)
    # The checksum comes from this checkout, but the PKGBUILD fetches the unit from GitHub at the
    # release tag (it is not a release asset), so render from that tag's checkout.
    sums[SHA256_UNIT]="$(sha256sum "$here/../systemd/serv@.service" | cut -d' ' -f1)"
    sums[SHA256_X86_64]="$(sha_of serv-cli-x86_64-unknown-linux-musl.tar.xz)"
    sums[SHA256_AARCH64]="$(sha_of serv-cli-aarch64-unknown-linux-musl.tar.xz)"
    ;;
  serv-cli)
    sums[SHA256_SOURCE]="$(sha_of source.tar.gz)"
    ;;
  *) echo "unknown package: $pkg" >&2; exit 2 ;;
esac

mkdir -p "$outdir"
content="$(cat "$template")"
content="${content//@VERSION@/$version}"
content="${content//@PKGVER@/$pkgver}"
content="${content//@CONFLICTS@/$conflicts_extra}"
content="${content//@BASE_URL@/$base_url}"
for k in "${!sums[@]}"; do content="${content//@$k@/${sums[$k]}}"; done
if grep -q '@[A-Z0-9_]*@' <<<"$content"; then echo "unreplaced placeholder in $pkg" >&2; exit 1; fi
printf '%s\n' "$content" > "$outdir/PKGBUILD"
