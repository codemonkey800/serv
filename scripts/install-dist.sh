#!/usr/bin/env bash
# Install the release workflow's dist binary from a reviewed upstream archive.
set -euo pipefail

repo="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
version="$(sed -n 's/^cargo-dist-version = "\([0-9][0-9.]*\)".*/\1/p' "$repo/dist-workspace.toml" | tr -d '\r')"
checksums="$repo/scripts/dist-${version}.sha256"
dest="${1:?usage: install-dist.sh INSTALL_DIRECTORY}"
machine="$(uname -m)"
case "$(uname -s):$machine" in
  Linux:x86_64) target=x86_64-unknown-linux-musl ;;
  Linux:aarch64|Linux:arm64) target=aarch64-unknown-linux-musl ;;
  Darwin:x86_64) target=x86_64-apple-darwin ;;
  Darwin:arm64) target=aarch64-apple-darwin ;;
  MINGW*:*|MSYS*:*)
    # Upstream ships a single Windows executable, also used on Windows ARM64 runners.
    target=x86_64-pc-windows-msvc
    dest="$(cygpath -u "$dest")"
    ;;
  *) echo "No reviewed dist archive for $(uname -s) $machine" >&2; exit 1 ;;
esac

archive_dir="cargo-dist-$target"
case "$target" in
  *-windows-*) archive="$archive_dir.zip"; binary=dist.exe; member=dist.exe ;;
  *) archive="$archive_dir.tar.xz"; binary=dist; member="$archive_dir/dist" ;;
esac
record="$(awk -v asset="*$archive" '{ sub(/\r$/, ""); if ($2 == asset) print $1 " " $2 }' "$checksums")"
if [[ ! "$record" =~ ^[0-9a-f]{64}\ \* ]]; then
  echo "Missing reviewed checksum for $archive (dist $version)" >&2
  exit 1
fi

scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
(
  cd "$scratch"
  curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL \
    "https://github.com/axodotdev/cargo-dist/releases/download/v$version/$archive" -o "$archive"
  if command -v sha256sum >/dev/null 2>&1; then
    printf '%s\n' "$record" | sha256sum --check -
  else
    printf '%s\n' "$record" | shasum -a 256 --check -
  fi
  case "$archive" in
    # Git Bash has no unzip on GitHub's Windows runners, and its tar can't read zip files.
    # The tar.exe that ships with Windows can.
    *.zip) "$(cygpath -u "$SYSTEMROOT")/System32/tar.exe" -xf "$archive" "$member" ;;
    *) tar -xJf "$archive" "$member" ;;
  esac
)
mkdir -p -- "$dest"
cp -- "$scratch/$member" "$dest/$binary"
chmod +x "$dest/$binary"
if [[ -n "${GITHUB_PATH:-}" ]]; then
  case "$target" in
    *-windows-*) cygpath -aw "$dest" >> "$GITHUB_PATH" ;;
    *) (cd "$dest" && pwd) >> "$GITHUB_PATH" ;;
  esac
fi
