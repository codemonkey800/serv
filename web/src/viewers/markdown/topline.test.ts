import { afterEach, describe, expect, it, vi } from 'vitest';
import { renderedTopLine } from './topline';

afterEach(() => {
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

const rect = (top: number, height: number, width = 600) =>
  ({ top, height, width, bottom: top + height, left: 0, right: width, x: 0, y: top }) as DOMRect;

/** A scroller at y = 0 (400px tall, scrolled) holding an article. Stubs every rect given by element. */
function page(html: string, rects: Record<string, [number, number]>, scrolled = 100) {
  const scroller = document.createElement('div');
  const article = document.createElement('article');
  article.innerHTML = html;
  scroller.append(article);
  document.body.append(scroller);
  Object.defineProperty(scroller, 'scrollTop', { value: scrolled, configurable: true });
  vi.spyOn(scroller, 'getBoundingClientRect').mockReturnValue(rect(0, 400));
  vi.spyOn(article, 'getBoundingClientRect').mockReturnValue(rect(-scrolled, 2000));
  for (const el of article.querySelectorAll<HTMLElement>('[id]')) {
    const [top, height] = rects[el.id] ?? [0, 0];
    vi.spyOn(el, 'getBoundingClientRect').mockReturnValue(rect(top, height, height ? 600 : 0));
  }
  return { scroller, article };
}

describe('renderedTopLine', () => {
  it('is line 1 when not scrolled, or without a scroller or article', () => {
    const { scroller, article } = page('<p id="a" data-src-line="3">x</p>', { a: [-50, 100] }, 0);
    expect(renderedTopLine(scroller, article)).toBe(1);
    expect(renderedTopLine(undefined, article)).toBe(1);
    expect(renderedTopLine(scroller, undefined)).toBe(1);
  });

  it('is line 1 when the scroller or the article has no layout', () => {
    const { scroller, article } = page('<p id="a" data-src-line="3">x</p>', { a: [-50, 100] });
    vi.spyOn(article, 'getBoundingClientRect').mockReturnValue(rect(0, 0, 0));
    expect(renderedTopLine(scroller, article)).toBe(1);
  });

  it('is the block crossing the top edge', () => {
    const { scroller, article } = page(
      '<p id="a" data-src-line="1">a</p><p id="b" data-src-line="5">b</p><p id="c" data-src-line="9">c</p>',
      { a: [-300, 100], b: [-50, 100], c: [100, 100] },
    );
    expect(renderedTopLine(scroller, article)).toBe(5);
  });

  describe('a long list or quote, with the edge between two items', () => {
    const items = (wrap: string) =>
      `<${wrap} id="c" data-src-line="5"><li id="i1" data-src-line="5">a</li><li id="i2" data-src-line="150">b</li><li id="i3" data-src-line="151">c</li></${wrap}>`;

    it('is the first item below the edge, not the list', () => {
      // The list spans the edge; item 1 ended above it, item 2 starts below.
      const { scroller, article } = page(items('ul'), { c: [-4000, 4200], i1: [-100, 90], i2: [20, 90], i3: [120, 90] });
      expect(renderedTopLine(scroller, article)).toBe(150);
    });

    it('does the same in a blockquote', () => {
      const html =
        '<blockquote id="c" data-src-line="2"><p id="p1" data-src-line="2">a</p><p id="p2" data-src-line="60">b</p></blockquote>';
      const { scroller, article } = page(html, { c: [-900, 1000], p1: [-100, 90], p2: [30, 90] });
      expect(renderedTopLine(scroller, article)).toBe(60);
    });

    it('is still the item crossing the edge when there is one', () => {
      const { scroller, article } = page(items('ul'), { c: [-4000, 4200], i1: [-100, 90], i2: [-20, 90], i3: [120, 90] });
      expect(renderedTopLine(scroller, article)).toBe(150);
    });
  });

  it('skips blocks with no size, such as those in a closed <details>', () => {
    const html =
      '<p id="a" data-src-line="1">a</p><details id="d" data-src-line="3"><p id="h" data-src-line="4">hidden</p></details><p id="b" data-src-line="8">b</p><p id="c" data-src-line="12">c</p>';
    const { scroller, article } = page(html, { a: [-300, 100], d: [-250, 30], b: [-50, 100], c: [100, 100] });
    // `h` has no layout; it must not send the editor to the top.
    expect(renderedTopLine(scroller, article)).toBe(8);
  });

  it('is the last line above the edge inside a raw HTML block after the last tagged block', () => {
    const html = '<p id="a" data-src-line="1">a</p><p id="b" data-src-line="7">b</p><div>raw html</div>';
    const { scroller, article } = page(html, { a: [-500, 100], b: [-300, 100] });
    expect(renderedTopLine(scroller, article)).toBe(7);
  });

  describe('a long fenced code block', () => {
    const fence = (lines: number) =>
      `<pre id="f" class="fence" data-src-line="10"><code>${Array.from({ length: lines }, (_, i) => `l${i}`).join('\n')}\n</code></pre><p id="n" data-src-line="${12 + lines}">n</p>`;

    it('estimates the line from how far into the block the edge is', () => {
      // 40 lines over 400px, the edge 200px in: the 21st line of the text, which starts on line 11.
      const { scroller, article } = page(fence(40), { f: [-200, 400], n: [300, 20] });
      expect(renderedTopLine(scroller, article)).toBe(10 + 1 + 20);
    });

    it('stays inside the block at its far end', () => {
      const { scroller, article } = page(fence(40), { f: [-399, 400], n: [300, 20] });
      expect(renderedTopLine(scroller, article)).toBe(10 + 1 + 39);
    });

    it('is the opening line for a one-line fence', () => {
      const { scroller, article } = page(fence(1), { f: [-5, 30], n: [300, 20] });
      expect(renderedTopLine(scroller, article)).toBe(10);
    });
  });

  it('maps a table with no tagged rows to its own line', () => {
    const html = '<table id="t" data-src-line="4"><tbody><tr><td>x</td></tr></tbody></table><p id="n" data-src-line="30">n</p>';
    const { scroller, article } = page(html, { t: [-200, 300], n: [150, 20] });
    expect(renderedTopLine(scroller, article)).toBe(4);
  });
});
