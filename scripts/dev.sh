#!/usr/bin/env bash
# Run serv and the Vite dev server together.
# Usage: scripts/dev.sh [folder] [port]
#   folder  directory to serve (default: current directory)
#   port    serv port (default: 8080); Vite proxies /__serv/ to it
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
folder="$(realpath "${1:-.}")"
port="${2:-8080}"

pids=()
cleanup() { kill "${pids[@]}" 2>/dev/null || true; }
trap cleanup EXIT INT TERM

# Vite serves the UI in dev, so skip the embedded web build.
(cd "$root" && SERV_SKIP_WEB_BUILD=1 cargo run -- -p "$port" "$folder") &
pids+=($!)

SERV_URL="http://127.0.0.1:$port" pnpm --dir "$root/web" dev &
pids+=($!)

wait -n
