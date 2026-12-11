#!/usr/bin/env bash
# Adds shell completions and the man page to the Homebrew formula that dist generates.
# Usage: packaging/homebrew/add-completions.sh <formula.rb>
# dist 0.34.0 has no setting for extra install steps, so the publish job runs this on
# serv-cli.rb before it pushes the formula to the tap. The two lines go right after
# `install_binary_aliases!` inside `def install`; they run the installed binary, which is
# the Homebrew convention.
# Edits the file in place. Exits non-zero and leaves the file as it was when the anchor line
# is missing or appears more than once, so a dist upgrade that changes its template fails the
# job loudly instead of pushing a formula without completions. A formula that already has both
# lines is left alone.
set -euo pipefail

[[ $# -eq 1 ]] || { echo "usage: $0 <formula.rb>" >&2; exit 2; }
formula="$1"
[[ -f "$formula" ]] || { echo "add-completions: no such file: $formula" >&2; exit 2; }

anchor='    install_binary_aliases!'
completions='    generate_completions_from_executable(bin/"serv", "--completions", shells: [:bash, :zsh, :fish])'
manpage='    (man1/"serv.1").write Utils.safe_popen_read(bin/"serv", "--manpage")'

has_line() { grep -qxF -- "$1" "$formula"; }

if has_line "$completions" && has_line "$manpage"; then
  echo "add-completions: $formula already has the completions and man page lines"
  exit 0
fi
if has_line "$completions" || has_line "$manpage"; then
  echo "add-completions: $formula has only one of the two lines; fix it by hand" >&2
  exit 1
fi

count="$(grep -cxF -- "$anchor" "$formula" || true)"
if [[ "$count" -ne 1 ]]; then
  echo "add-completions: expected exactly one '${anchor# *}' line in $formula, found $count" >&2
  exit 1
fi

tmp="$(mktemp "$formula.XXXXXX")"
trap 'rm -f "$tmp"' EXIT
awk -v anchor="$anchor" -v completions="$completions" -v manpage="$manpage" '
  { print }
  $0 == anchor { print completions; print manpage }
' "$formula" >"$tmp"
cat "$tmp" >"$formula"
echo "add-completions: patched $formula"
