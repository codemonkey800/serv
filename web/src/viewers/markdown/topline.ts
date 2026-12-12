// Where the Markdown viewer is scrolled to, as a 1-based source line, so the editor opens on the same one.

/**
 * The source line at the top of the rendered article. Blocks carry `data-src-line`; the last one
 * (the innermost, in document order) that crosses the scroller's top edge wins, else the first one
 * below it. Gives 1 when nothing is scrolled, there is no block, or there is no layout.
 */
export function renderedTopLine(scroller: HTMLElement | undefined, article: HTMLElement | undefined): number {
  if (!scroller || !article || !scroller.scrollTop) return 1;
  const top = scroller.getBoundingClientRect().top;
  let crossing = 0;
  for (const el of article.querySelectorAll<HTMLElement>('[data-src-line]')) {
    const n = Number(el.dataset.srcLine);
    if (!Number.isFinite(n) || n < 1) continue;
    const r = el.getBoundingClientRect();
    // No layout: every rect is empty, so nothing here says where the viewer is.
    if (!r.height && !r.width) return 1;
    if (r.top > top) return crossing || n;
    if (r.bottom > top) crossing = n;
  }
  return crossing || 1;
}

type Pos = { node: Node; offset: number };

/** The text position under a viewport point: the standard call, else the older WebKit/Blink one. */
function caretAt(x: number, y: number): Pos | null {
  const d = document as Document & {
    caretPositionFromPoint?: (x: number, y: number) => { offsetNode: Node; offset: number } | null;
    caretRangeFromPoint?: (x: number, y: number) => Range | null;
  };
  if (typeof d.caretPositionFromPoint === 'function') {
    const p = d.caretPositionFromPoint(x, y);
    if (p) return { node: p.offsetNode, offset: p.offset };
  }
  if (typeof d.caretRangeFromPoint === 'function') {
    const r = d.caretRangeFromPoint(x, y);
    if (r) return { node: r.startContainer, offset: r.startOffset };
  }
  return null;
}

const px = (v: string) => {
  const n = parseFloat(v);
  return Number.isFinite(n) ? n : 0;
};

/**
 * The source line at the top of the raw view, a single `<pre>` with no element per line: the browser
 * is asked for the text position just inside the `<pre>`, half a line below the scroller's top edge,
 * and the newlines before it are counted. Gives 1 when nothing is scrolled, the browser has no such
 * call, or the point is not in the `<pre>`.
 */
export function rawTopLine(scroller: HTMLElement | undefined, pre: HTMLElement | undefined): number {
  if (!scroller || !pre || !scroller.scrollTop) return 1;
  const s = scroller.getBoundingClientRect();
  const r = pre.getBoundingClientRect();
  if (!r.height && !r.width) return 1;
  const cs = getComputedStyle(pre);
  const half = (px(cs.lineHeight) || px(cs.fontSize) * 1.4 || 16) / 2;
  const left = r.left + px(cs.borderLeftWidth) + px(cs.paddingLeft);
  const contentTop = r.top + px(cs.borderTopWidth) + px(cs.paddingTop);
  const p = caretAt(left + 1, Math.max(s.top + half, contentTop + half));
  if (!p || !pre.contains(p.node)) return 1;
  const before = document.createRange();
  before.setStart(pre, 0);
  try {
    before.setEnd(p.node, p.offset);
  } catch {
    return 1;
  }
  let n = 1;
  for (const c of before.toString()) if (c === '\n') n++;
  return n;
}
