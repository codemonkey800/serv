import { afterEach, describe, expect, it, vi } from 'vitest';
import { firstVisibleLine } from './topline';

afterEach(() => {
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

const rect = (top: number, height: number) => ({ top, height, width: 100, bottom: top + height, left: 0, right: 100, x: 0, y: top }) as DOMRect;

/** A scroller at y = 100 whose rows are 20px tall, with `scrolled` pixels already scrolled off. */
function scroller(rows: number, scrolled: number, sel = 'cl'): HTMLElement {
  const el = document.createElement('div');
  vi.spyOn(el, 'getBoundingClientRect').mockReturnValue(rect(100, 400));
  for (let n = 1; n <= rows; n++) {
    const row = document.createElement('div');
    row.className = sel;
    row.dataset.line = String(n);
    vi.spyOn(row, 'getBoundingClientRect').mockReturnValue(rect(100 + (n - 1) * 20 - scrolled, 20));
    el.append(row);
  }
  document.body.append(el);
  return el;
}

describe('firstVisibleLine', () => {
  it('is line 1 at the top', () => {
    expect(firstVisibleLine(scroller(50, 0))).toBe(1);
  });

  it('is the row at the top edge when scrolled by whole rows', () => {
    expect(firstVisibleLine(scroller(50, 80))).toBe(5);
  });

  it('rounds a half-cut row to the nearest line', () => {
    // Row 5 has its top 4px above the edge: more than half still shows, so it stays the top line.
    expect(firstVisibleLine(scroller(50, 84))).toBe(5);
    // Row 5 has 14px above the edge: less than half shows, so the next row is the top line.
    expect(firstVisibleLine(scroller(50, 94))).toBe(6);
  });

  it('only looks at rows the selector matches', () => {
    const el = scroller(10, 40);
    const stray = document.createElement('div');
    stray.dataset.line = '99';
    el.prepend(stray);
    expect(firstVisibleLine(el, '.cl[data-line]')).toBe(3);
  });

  it('is line 1 with no scroller or no rows', () => {
    expect(firstVisibleLine(undefined)).toBe(1);
    expect(firstVisibleLine(null)).toBe(1);
    expect(firstVisibleLine(scroller(0, 0))).toBe(1);
  });

  it('is line 1 without layout', () => {
    const el = document.createElement('div');
    for (let n = 1; n <= 5; n++) {
      const row = document.createElement('div');
      row.dataset.line = String(n);
      el.append(row);
    }
    document.body.append(el);
    // jsdom measures every element as empty, like a hidden viewer.
    expect(firstVisibleLine(el)).toBe(1);
  });

  it('is a row that fills the viewer even when its middle is above the edge', () => {
    // A wrapped row 900px tall (the viewer is 400): cut 500px at the top, so its middle is above the
    // edge, but it runs past the bottom, so the next row is never on screen.
    const el = document.createElement('div');
    vi.spyOn(el, 'getBoundingClientRect').mockReturnValue(rect(100, 400));
    const tops = [[1, -420, 20], [2, -400, 900], [3, 500, 20]];
    for (const [n, top, h] of tops) {
      const row = document.createElement('div');
      row.className = 'cl';
      row.dataset.line = String(n);
      vi.spyOn(row, 'getBoundingClientRect').mockReturnValue(rect(top, h));
      el.append(row);
    }
    document.body.append(el);
    expect(firstVisibleLine(el)).toBe(2);
  });

  it('still rounds a tall row that ends inside the viewer', () => {
    // 300px row cut 200px at the top: its middle is above the edge and it ends in view, so the next row.
    const el = document.createElement('div');
    vi.spyOn(el, 'getBoundingClientRect').mockReturnValue(rect(100, 400));
    for (const [n, top, h] of [[1, -100, 300], [2, 200, 20]]) {
      const row = document.createElement('div');
      row.dataset.line = String(n);
      vi.spyOn(row, 'getBoundingClientRect').mockReturnValue(rect(top, h));
      el.append(row);
    }
    document.body.append(el);
    expect(firstVisibleLine(el)).toBe(2);
  });

  it('is the last row when every row is above the edge', () => {
    expect(firstVisibleLine(scroller(5, 1000))).toBe(5);
  });
});
