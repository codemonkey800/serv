#!/usr/bin/env python3
"""Turns the half-block QR code in serv's banner into an SVG with one square per module.

    qr-svg.py banner.txt qr.svg

Each character cell stacks two modules. The glyphs are drawn in the terminal's foreground colour,
so a glyph's ink is a light module and a blank is a dark one, as on screen.
"""
import sys

src, dst = sys.argv[1], sys.argv[2]
rows = [l.rstrip("\n") for l in open(src, encoding="utf-8") if set(l.strip()) & set("█▀▄")]
width = max(len(r) for r in rows)
top = {"█": 1, "▀": 1, "▄": 0, " ": 0}
bot = {"█": 1, "▄": 1, "▀": 0, " ": 0}
grid = []
for r in rows:
    r = r.ljust(width)
    grid.append([top[c] for c in r])
    grid.append([bot[c] for c in r])
while grid and not any(grid[-1]):  # the last text row holds only half a cell
    grid.pop()
rects = "".join(
    f'<rect x="{x}" y="{y}" width="1" height="1"/>'
    for y, row in enumerate(grid) for x, v in enumerate(row) if v
)
with open(dst, "w") as f:
    f.write(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {len(grid)}" '
        f'shape-rendering="crispEdges"><g fill="#E9EDF3">{rects}</g></svg>\n'
    )
print(f"{dst}: {width}x{len(grid)} modules")
