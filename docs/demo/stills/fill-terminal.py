#!/usr/bin/env python3
"""Puts the captured banner (assets/capture/terminal.txt) into compositions/terminal.html, between its markers.

The QR code's half blocks are dropped: the composition draws terminal-qr.svg in their place.
"""
import html
import re
from pathlib import Path

here = Path(__file__).parent
page = here / "compositions/terminal.html"
lines = (here / "assets/capture/terminal.txt").read_text(encoding="utf-8").splitlines()
text = [l for l in lines if not set(l) & set("█▀▄")]
end = text.index("Hit Ctrl-C to stop.")


def markup(line):
    line = html.escape(line, quote=False)
    return re.sub(r"^(  \w+: +)", r'<span class="dim">\1</span>', line)


banner = "\n".join(markup(l) for l in text[:end] if l.strip())
src = page.read_text(encoding="utf-8")
new, n = re.subn(r"(<!-- banner -->).*?(<!-- /banner -->)", lambda m: m[1] + banner + m[2], src, flags=re.S)
assert n == 1, "terminal.html needs one banner marker pair"
page.write_text(new, encoding="utf-8")
