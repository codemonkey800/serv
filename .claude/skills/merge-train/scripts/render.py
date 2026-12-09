#!/usr/bin/env python3
"""Render the merge coordinator's instruction file from the template.

Usage: render.py <vars.json> <out-dir>

vars.json:
{
  "shared": {"LABEL": "wave 3", "SLUG": "wave3", "REPO": "owner/name",
             "PRIMARY": "/abs/path", "BASE": "main", ...},
  "prs": [{"PR": 58, "ISSUE": 29, "TITLE": "Health check endpoint",
           "BRANCH": "feat/health-endpoint", "WT": "/abs/worktree",
           "SIZE": "10 files, +280/-11"}]
}

ISSUE may be null for a PR with no issue. The script adds PR_TABLE, PR_COUNT
and CONFLICTS_CMD itself. Writes <out-dir>/merge-train-<SLUG>.md and exits
non-zero if any {PLACEHOLDER} is left unfilled.
"""

import json
import re
import shlex
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
TEMPLATE = HERE.parent / "reference" / "coordinator-template.md"
CONFLICTS = HERE / "conflicts.py"
PLACEHOLDER = re.compile(r"\{([A-Z_]+)\}")
PR_KEYS = ("PR", "TITLE", "BRANCH", "WT", "SIZE")


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    spec = json.loads(Path(sys.argv[1]).read_text())
    values = dict(spec.get("shared", {}))
    prs = spec.get("prs", [])
    if not prs:
        print("no prs in vars.json", file=sys.stderr)
        return 1
    for pr in prs:
        gone = [k for k in PR_KEYS if not pr.get(k)]
        if gone:
            print(f"PR {pr.get('PR')}: missing {', '.join(gone)}", file=sys.stderr)
            return 1

    rows = ["| PR | Issue | Branch | Worktree | Size |", "|---|---|---|---|---|"]
    for pr in prs:
        issue = f"#{pr['ISSUE']} {pr['TITLE']}" if pr.get("ISSUE") else f"none ({pr['TITLE']})"
        rows.append(f"| #{pr['PR']} | {issue} | {pr['BRANCH']} | {pr['WT']} | {pr['SIZE']} |")
    values["PR_TABLE"] = "\n".join(rows)
    values["PR_COUNT"] = len(prs)

    template = TEMPLATE.read_text()
    needed = set(PLACEHOLDER.findall(template)) - {"CONFLICTS_CMD"}
    missing = sorted(k for k in needed if k not in values)
    if missing:
        print(f"missing {', '.join(missing)}", file=sys.stderr)
        return 1
    values["CONFLICTS_CMD"] = " ".join(
        ["python3", shlex.quote(str(CONFLICTS)), shlex.quote(f"origin/{values['BASE']}")]
        + [shlex.quote(f"#{pr['PR']}=origin/{pr['BRANCH']}") for pr in prs]
    )

    # Single pass, so a value that itself contains {BRACES} is left alone.
    text = PLACEHOLDER.sub(lambda m: str(values[m.group(1)]), template)
    out = Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    path = out / f"merge-train-{values['SLUG']}.md"
    path.write_text(text)
    print(path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
