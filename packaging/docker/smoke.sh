#!/usr/bin/env bash
# Smoke test for the Docker image: it starts, serves, is healthy and stops cleanly.
# Usage: packaging/docker/smoke.sh <image> [platform] [expected-version]
#   platform          e.g. linux/arm64 (default: the host's)
#   expected-version  the version `serv --version` must print, e.g. 0.1.0
# Containers publish only on 127.0.0.1 with an ephemeral port and are removed on exit.
set -euo pipefail

if [[ $# -lt 1 || $# -gt 3 ]]; then
  echo "usage: $0 <image> [platform] [expected-version]" >&2
  exit 2
fi
image="$1"
platform="${2:-}"
expected="${3:-}"

platform_args=()
[[ -n "$platform" ]] && platform_args=(--platform "$platform")

tmp="$(mktemp -d)"
containers=()
cleanup() {
  local c
  for c in ${containers[@]+"${containers[@]}"}; do
    docker rm -f -v "$c" >/dev/null 2>&1 || true
  done
  rm -rf "$tmp"
}
trap cleanup EXIT

fail() { echo "smoke: FAIL: $*" >&2; exit 1; }

# The CI runner's UID is not 1000, so the fixture must be readable by "other".
mkdir "$tmp/data"
printf 'hello from serv\n' > "$tmp/data/hello.txt"
chmod 755 "$tmp/data"
chmod 644 "$tmp/data/hello.txt"

# start <name> <docker run args…>: starts a container, sets $port to its published port.
start() {
  local name="$1"
  shift
  containers+=("$name")
  docker run -d --name "$name" ${platform_args[@]+"${platform_args[@]}"} \
    -p 127.0.0.1::8080 --health-interval=2s "$@" >/dev/null \
    || fail "could not start $name"
  port="$(docker port "$name" 8080/tcp | sed -n 's/^127\.0\.0\.1:\([0-9]*\)$/\1/p' | head -n1)"
  [[ -n "$port" ]] || fail "no published port for $name"
}

# wait_for <what> <command…>: polls for up to 30 s (emulated arm64 starts slowly).
wait_for() {
  local what="$1"
  shift
  local _
  for _ in $(seq 1 60); do
    "$@" && return 0
    sleep 0.5
  done
  return 1
}

health_is() { [[ "$(docker inspect -f '{{.State.Health.Status}}' "$1")" == "$2" ]]; }
serves_ok() { [[ "$(curl -sS --max-time 5 "http://127.0.0.1:$port/__serv/health" 2>/dev/null)" == ok ]]; }

# stop_clean <name>: docker stop must be quick and the exit code 0.
stop_clean() {
  local name="$1" start end secs code
  start="$(date +%s.%N)"
  docker stop "$name" >/dev/null || fail "docker stop $name failed"
  end="$(date +%s.%N)"
  secs="$(awk -v a="$start" -v b="$end" 'BEGIN { printf "%.1f", b - a }')"
  code="$(docker inspect -f '{{.State.ExitCode}}' "$name")"
  if awk -v s="$secs" 'BEGIN { exit !(s >= 5) }'; then
    fail "docker stop took ${secs} s: this serv does not handle SIGTERM"
  fi
  [[ "$code" == 0 ]] || fail "$name exited with code $code after docker stop (expected 0)"
  echo "smoke: $name stopped in ${secs} s, exit code 0"
}

# 1. Arguments reach serv, and it is the version we expect.
version="$(docker run --rm ${platform_args[@]+"${platform_args[@]}"} "$image" --version)" \
  || fail "--version exited non-zero"
[[ "$version" == serv\ * ]] || fail "--version printed '$version', expected 'serv <version>'"
if [[ -n "$expected" && "$version" != "serv $expected" ]]; then
  fail "--version printed '$version', expected 'serv $expected'"
fi
echo "smoke: $version"

# 2. Start it, read-only, with the fixture folder.
name="serv-smoke-$$"
start "$name" -v "$tmp/data:/data:ro" "$image"
echo "smoke: $name on http://127.0.0.1:$port"

# 3. Health endpoint.
wait_for "health" serves_ok || { docker logs "$name" >&2 || true; fail "/__serv/health never answered ok"; }
echo "smoke: /__serv/health -> ok"

# 4. A file from the mounted folder.
curl -sS --max-time 10 -o "$tmp/hello.txt" "http://127.0.0.1:$port/hello.txt" \
  || fail "could not fetch /hello.txt"
cmp -s "$tmp/hello.txt" "$tmp/data/hello.txt" || fail "/hello.txt does not match the mounted file"
echo "smoke: GET /hello.txt matches"

# 5. The real UI is embedded.
curl -sS --max-time 10 -o "$tmp/index.html" "http://127.0.0.1:$port/__serv/assets/index.html" \
  || fail "could not fetch index.html"
grep -q 'immutable/' "$tmp/index.html" \
  || fail "index.html does not reference immutable/ assets (placeholder UI?)"
echo "smoke: UI assets embedded"

# 6. The user, and a writable cache folder.
uid="$(docker exec "$name" id -u)" || fail "docker exec failed"
[[ "$uid" == 1000 ]] || fail "runs as UID $uid, expected 1000"
docker exec "$name" sh -c 'touch /var/cache/serv/.smoke && rm /var/cache/serv/.smoke' \
  || fail "the container user cannot write to /var/cache/serv"
echo "smoke: runs as 1000, /var/cache/serv is writable"

# 7. The image's own health check.
wait_for "healthy" health_is "$name" healthy \
  || fail "container never became healthy (status: $(docker inspect -f '{{.State.Health.Status}}' "$name"))"
echo "smoke: health check -> healthy"

# 8. A clean, quick stop.
stop_clean "$name"

# 9. Hardened: read-only root, another UID, a tmpfs cache.
name="serv-smoke-ro-$$"
start "$name" --read-only --user 4242:4242 --tmpfs /var/cache/serv -v "$tmp/data:/data:ro" "$image"
wait_for "health" serves_ok \
  || { docker logs "$name" >&2 || true; fail "read-only container: /__serv/health never answered ok"; }
curl -sS --max-time 10 -o "$tmp/hello-ro.txt" "http://127.0.0.1:$port/hello.txt" \
  || fail "read-only container: could not fetch /hello.txt"
cmp -s "$tmp/hello-ro.txt" "$tmp/data/hello.txt" \
  || fail "read-only container: /hello.txt does not match"
echo "smoke: read-only, UID 4242 serves hello.txt"
stop_clean "$name"

echo "smoke: OK ($image)"
