// Where a viewer is scrolled to, as a 1-based source line, so the editor can open on the same one.

/**
 * The line at the top of `scroller`: the first row (an element matching `selector` that carries a
 * `data-line`) whose vertical middle is at or below the scroller's top edge. That rounds a half-cut
 * row to the nearest line. A row cut at the top that runs past the bottom too (a wrapped line
 * taller than the viewer) is the top line, as the next row is never on screen. Gives 1 when there is no scroller, no row, or no layout (a hidden
 * viewer measures as empty), so a viewer that cannot tell opens the editor at the top.
 */
export function firstVisibleLine(scroller: Element | null | undefined, selector = '[data-line]'): number {
  if (!scroller) return 1;
  const rows = scroller.querySelectorAll<HTMLElement>(selector);
  if (!rows.length) return 1;
  const { top, bottom } = scroller.getBoundingClientRect();
  let last = 1;
  for (const row of rows) {
    const n = Number(row.dataset.line);
    if (!Number.isFinite(n) || n < 1) continue;
    const r = row.getBoundingClientRect();
    // No layout: every rect is empty, so nothing here says where the viewer is.
    if (!r.height && !r.width) return 1;
    if (r.top + r.height / 2 >= top) return n;
    if (r.top < top && r.bottom >= bottom) return n;
    last = n;
  }
  return last;
}
