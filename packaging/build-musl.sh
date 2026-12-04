#!/usr/bin/env bash
# Builds the x86_64-unknown-linux-musl binary in Docker and copies it to <outdir>/serv.
# Usage: packaging/build-musl.sh [outdir]   (default: target/musl-local)
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
root="$PWD"
out="${1:-target/musl-local}"
image="rust:1.100.1-alpine3.24"
name="serv-musl-build-$$-$(date +%s)"

# Build the UI on the host so the image needs no Node.
pnpm --dir web install --frozen-lockfile
pnpm --dir web run build

cleanup() { docker rm -f "$name" >/dev/null 2>&1 || true; }
trap cleanup EXIT

# The worktree is mounted read-only and copied inside, so nothing root-owned lands on the host.
docker run --name "$name" -v "$root":/src:ro -e SERV_WEB_PREBUILT=1 "$image" sh -euc '
  apk add --no-cache musl-dev build-base cmake perl >/dev/null
  mkdir /work
  cd /src
  tar --exclude=./target --exclude=./web/node_modules --exclude=./.git -cf - . | tar -xf - -C /work
  cd /work
  cargo build --release --locked --target x86_64-unknown-linux-musl
'

mkdir -p "$out"
docker cp "$name:/work/target/x86_64-unknown-linux-musl/release/serv" "$out/serv"
echo "built $out/serv"
