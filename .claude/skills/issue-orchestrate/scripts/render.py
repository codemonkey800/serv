#!/usr/bin/env python3
"""Render one orchestrator instruction file per issue from the template.

Usage: render.py <vars.json> <out-dir>

vars.json:
{
  "shared": {"REPO": "owner/name", "PRIMARY": "/abs/path", "BASE": "main", ...},
  "issues": [{"N": 11, "TITLE": "...", "BRANCH": "feat/x", "WT": "/abs/wt",
              "SLUG": "x", "CONTEXT": "- ..."}]
}

Per-issue keys win over shared keys. Writes <out-dir>/issue-<N>.md and exits
non-zero if any {PLACEHOLDER} is left unfilled.
"""

import json
import re
import sys
from pathlib import Path

TEMPLATE = Path(__file__).resolve().parent.parent / "reference" / "orchestrator-template.md"
PLACEHOLDER = re.compile(r"\{([A-Z_]+)\}")


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    spec = json.loads(Path(sys.argv[1]).read_text())
    out = Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    template = TEMPLATE.read_text()
    failed = False
    for issue in spec["issues"]:
        values = {**spec.get("shared", {}), **issue}
        missing = sorted({k for k in PLACEHOLDER.findall(template) if k not in values})
        if missing:
            print(f"issue {issue.get('N')}: missing {', '.join(missing)}", file=sys.stderr)
            failed = True
            continue
        # Single pass, so a value that itself contains {BRACES} is left alone.
        text = PLACEHOLDER.sub(lambda m: str(values[m.group(1)]), template)
        path = out / f"issue-{values['N']}.md"
        path.write_text(text)
        print(path)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
