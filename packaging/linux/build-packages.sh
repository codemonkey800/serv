#!/usr/bin/env bash
# Build the .deb and .rpm for one target from a prebuilt serv binary.
# Usage: packaging/linux/build-packages.sh <target-triple> <serv-binary> <outdir> [host-serv]
#   target-triple: x86_64-unknown-linux-musl | aarch64-unknown-linux-musl
#   host-serv: a serv binary this machine can run, used to print the shell
#     completions and the man page that the packages install. Defaults to
#     <serv-binary>. Pass it when <serv-binary> is for another CPU (the
#     files are plain text and the same for every CPU). Its --version must
#     match the version in Cargo.toml.
# Needs cargo-deb and cargo-generate-rpm on PATH. Nothing is compiled or stripped
# (the host strip cannot handle the other architecture).
# Output: serv-cli_<ver>-1_{amd64,arm64}.deb, serv-cli-<ver>-1.{x86_64,aarch64}.rpm
set -euo pipefail

if [[ $# -ne 3 && $# -ne 4 ]]; then
  echo "usage: $0 <target-triple> <serv-binary> <outdir> [host-serv]" >&2
  exit 2
fi
target="$1"
bin="$2"
outdir="$3"
host_serv="${4:-$2}"

case "$target" in
  x86_64-unknown-linux-musl) deb_arch=amd64; rpm_arch=x86_64 ;;
  aarch64-unknown-linux-musl) deb_arch=arm64; rpm_arch=aarch64 ;;
  *) echo "error: unsupported target '$target'" >&2; exit 2 ;;
esac

for tool in cargo-deb cargo-generate-rpm; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: $tool is not on PATH (cargo install --locked $tool)" >&2
    exit 1
  fi
done
if [[ ! -f "$bin" ]]; then
  echo "error: binary not found: $bin" >&2
  exit 1
fi

if [[ ! -f "$host_serv" ]]; then
  echo "error: host serv not found: $host_serv" >&2
  exit 1
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
mkdir -p "$outdir"
outdir="$(cd "$outdir" && pwd)"
bin="$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")"
host_serv="$(cd "$(dirname "$host_serv")" && pwd)/$(basename "$host_serv")"

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -n 1)"
if [[ -z "$version" ]]; then
  echo "error: could not read version from Cargo.toml" >&2
  exit 1
fi

# Both tools map the "target/release/" asset prefix to <target-dir>/<triple>/release/
# when --target is given. Use a scratch target dir so the repo stays untouched.
tdir="$(mktemp -d)"
trap 'rm -rf "$tdir"' EXIT
mkdir -p "$tdir/$target/release"
install -m 755 "$bin" "$tdir/$target/release/serv"

# Print the completions and the man page with a serv this machine can run. They
# are text and do not depend on the CPU, and both binaries come from the same
# build, so for a cross-built target the host binary's output is used.
if ! host_version="$("$host_serv" --version 2>/dev/null)"; then
  echo "error: cannot run '$host_serv'; it may be built for another CPU." >&2
  echo "       Pass a serv binary this machine can run as the 4th argument:" >&2
  echo "       $0 <target-triple> <serv-binary> <outdir> <host-serv>" >&2
  exit 1
fi
if [[ "$host_version" != "serv $version" ]]; then
  echo "error: '$host_serv' reports '$host_version', not version $version from Cargo.toml" >&2
  exit 1
fi

assets="$tdir/$target/release/assets"
mkdir -p "$assets"
"$host_serv" --completions bash >"$assets/serv.bash"
"$host_serv" --completions zsh >"$assets/_serv"
"$host_serv" --completions fish >"$assets/serv.fish"
"$host_serv" --manpage >"$tdir/serv.1"
for f in "$assets/serv.bash" "$assets/_serv" "$assets/serv.fish" "$tdir/serv.1"; do
  if [[ ! -s "$f" ]]; then
    echo "error: generated ${f##*/} is empty" >&2
    exit 1
  fi
done
# Compress only after the empty check: gzip of empty input is not empty.
gzip -9n <"$tdir/serv.1" >"$assets/serv.1.gz"

deb="serv-cli_${version}-1_${deb_arch}.deb"
rpm="serv-cli-${version}-1.${rpm_arch}.rpm"

cd "$root"
export CARGO_TARGET_DIR="$tdir"

cargo-deb --no-build --no-strip --target "$target" --output "$outdir/$deb"

# --auto-req disabled: the binary is static and the host cannot inspect a foreign one.
cargo-generate-rpm --target "$target" --auto-req disabled --output "$outdir/$rpm"

echo "built: $outdir/$deb"
echo "built: $outdir/$rpm"
