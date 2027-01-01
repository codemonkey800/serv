#!/usr/bin/env bash
# Renders the winget manifests (version, installer, en-US default locale) for a release.
# Usage: packaging/winget/render.sh <version> <outdir> [--base-url URL]
#   version     release version without the leading "v", e.g. 0.1.0
#   outdir      manifests are written to <outdir>/manifests/c/codemonkey800/serv-cli/<version>/
#   --base-url  where the release zips and their .sha256 files live
#               (default: https://github.com/codemonkey800/serv/releases/download/v<version>;
#               file:///some/folder works for local tests)
set -euo pipefail

usage() { echo "usage: $0 <version> <outdir> [--base-url URL]" >&2; exit 2; }

[[ $# -ge 2 ]] || usage
version="$1" outdir="$2"
shift 2
base_url="https://github.com/codemonkey800/serv/releases/download/v${version}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --base-url) [[ $# -ge 2 ]] || usage; base_url="$2"; shift 2 ;;
    *) usage ;;
  esac
done
base_url="${base_url%/}"
[[ "$version" =~ ^[0-9]+(\.[0-9]+)*([-+][0-9A-Za-z.-]+)?$ ]] || { echo "bad version: $version" >&2; exit 2; }

id="codemonkey800.serv-cli"
schema="1.28.0"
repo="https://github.com/codemonkey800/serv"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
description="$(sed -n 's/^description = "\(.*\)"$/\1/p' "$here/../../Cargo.toml" | head -n1)"
[[ -n "$description" ]] || { echo "cannot read description from Cargo.toml" >&2; exit 1; }

sha_of() {
  local asset="$1" line
  line="$(curl -fsSL "$base_url/$asset.sha256")" || { echo "cannot fetch $base_url/$asset.sha256" >&2; exit 1; }
  line="${line%%[[:space:]]*}"
  [[ "$line" =~ ^[0-9a-fA-F]{64}$ ]] || { echo "bad checksum in $asset.sha256" >&2; exit 1; }
  printf '%s' "${line^^}"
}

x64_asset="serv-cli-x86_64-pc-windows-msvc.zip"
arm64_asset="serv-cli-aarch64-pc-windows-msvc.zip"
x64_sha="$(sha_of "$x64_asset")"
arm64_sha="$(sha_of "$arm64_asset")"

dir="$outdir/manifests/c/codemonkey800/serv-cli/$version"
mkdir -p "$dir"

cat > "$dir/$id.yaml" <<YAML
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.version.${schema}.schema.json
PackageIdentifier: $id
PackageVersion: $version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: $schema
YAML

cat > "$dir/$id.installer.yaml" <<YAML
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.installer.${schema}.schema.json
PackageIdentifier: $id
PackageVersion: $version
InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
- RelativeFilePath: serv.exe
  PortableCommandAlias: serv
Installers:
- Architecture: x64
  InstallerUrl: $base_url/$x64_asset
  InstallerSha256: $x64_sha
- Architecture: arm64
  InstallerUrl: $base_url/$arm64_asset
  InstallerSha256: $arm64_sha
ManifestType: installer
ManifestVersion: $schema
YAML

cat > "$dir/$id.locale.en-US.yaml" <<YAML
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.defaultLocale.${schema}.schema.json
PackageIdentifier: $id
PackageVersion: $version
PackageLocale: en-US
Publisher: Jeremy Asuncion
PublisherUrl: https://github.com/codemonkey800
Author: Jeremy Asuncion
PackageName: serv
PackageUrl: $repo
License: MIT
LicenseUrl: $repo/blob/main/LICENSE
ShortDescription: $description
Moniker: serv-cli
Tags:
- file-browser
- file-server
- file-sharing
- self-hosted
- webdav
ReleaseNotesUrl: $repo/releases/tag/v$version
ManifestType: defaultLocale
ManifestVersion: $schema
YAML

echo "wrote $dir"
