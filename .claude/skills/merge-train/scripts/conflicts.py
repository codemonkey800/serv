#!/usr/bin/env python3
"""Report which branches conflict with the base and with each other, and pick
the one to merge next.

Usage: conflicts.py <base-ref> [label=]<ref> [[label=]<ref> ...]

    conflicts.py origin/main '#58=origin/feat/health' '#59=origin/feat/switches'

Read-only: it uses `git merge-tree --write-tree`, which touches neither the
index nor the working tree. Run `git fetch origin --prune` first.

Pick rule: a ref that is clean against the base beats one that isn't, then the
fewest conflicts with the other refs, then the smallest diff. The ref that
conflicts with the most others therefore goes last, and its conflicts are
resolved once, against everything.
"""

import re
import subprocess
import sys
from itertools import combinations


def git(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *args], capture_output=True, text=True)


def must(*args: str) -> str:
    done = git(*args)
    if done.returncode != 0:
        sys.exit(f"git {' '.join(args)} failed: {done.stderr.strip()}")
    return done.stdout.strip()


def conflicted_files(a: str, b: str) -> list[str] | None:
    """Files that conflict when merging b into a; [] when clean."""
    done = git("merge-tree", "--write-tree", "--name-only", a, b)
    if done.returncode == 0:
        return []
    if done.returncode != 1:
        sys.exit(f"git merge-tree {a} {b} failed: {done.stderr.strip()}")
    # Output: the tree id, the conflicted paths, a blank line, then messages.
    files = []
    for line in done.stdout.splitlines()[1:]:
        if not line:
            break
        files.append(line)
    return files or ["(conflict, no path reported)"]


def diff_size(base: str, ref: str) -> tuple[int, int]:
    stat = must("diff", "--shortstat", f"{base}...{ref}")
    files = re.search(r"(\d+) files? changed", stat)
    lines = sum(int(n) for n in re.findall(r"(\d+) (?:insertion|deletion)", stat))
    return (int(files.group(1)) if files else 0, lines)


def main() -> int:
    if len(sys.argv) < 3:
        print(__doc__, file=sys.stderr)
        return 2
    base = sys.argv[1]
    refs: dict[str, str] = {}
    for arg in sys.argv[2:]:
        label, sep, ref = arg.partition("=")
        refs[label if sep else arg] = ref if sep else arg
    for ref in (base, *refs.values()):
        if git("rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}").returncode:
            sys.exit(f"not a commit: {ref} (fetch first, and drop merged PRs)")

    vs_base = {label: conflicted_files(base, ref) for label, ref in refs.items()}
    pairs = {
        (a, b): conflicted_files(refs[a], refs[b]) for a, b in combinations(refs, 2)
    }
    rivals: dict[str, list[str]] = {label: [] for label in refs}
    for (a, b), files in pairs.items():
        if files:
            rivals[a].append(b)
            rivals[b].append(a)
    size = {label: diff_size(base, ref) for label, ref in refs.items()}
    behind = {
        label: must("rev-list", "--count", f"{ref}..{base}")
        for label, ref in refs.items()
    }

    print(f"base {base} @ {must('rev-parse', '--short', base)}")
    rows = [("PR", "behind", "files", "lines", "vs base", "conflicts with")]
    for label in refs:
        rows.append(
            (
                label,
                behind[label],
                str(size[label][0]),
                str(size[label][1]),
                "CONFLICT" if vs_base[label] else "clean",
                ", ".join(rivals[label]) or "-",
            )
        )
    widths = [max(len(row[i]) for row in rows) for i in range(len(rows[0]))]
    for row in rows:
        print("  ".join(cell.ljust(widths[i]) for i, cell in enumerate(row)).rstrip())

    details = [
        (f"{base} x {label}", files) for label, files in vs_base.items() if files
    ] + [(f"{a} x {b}", files) for (a, b), files in pairs.items() if files]
    if details:
        print("\nconflicting files:")
        for name, files in details:
            print(f"  {name}: {', '.join(files)}")

    pick = min(refs, key=lambda l: (bool(vs_base[l]), len(rivals[l]), size[l][1], l))
    state = "conflicts with base" if vs_base[pick] else "clean against base"
    print(
        f"\nnext: {pick} ({state}, conflicts with {len(rivals[pick])} other, "
        f"{size[pick][1]} lines)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
