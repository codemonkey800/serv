import { describe, expect, it } from 'vitest';
import { countLines, LineMap } from './linemap';

describe('LineMap', () => {
  const map = (counts: number[]) => {
    const m = new LineMap();
    m.reset(counts.length);
    counts.forEach((c, i) => m.set(i, c));
    return m;
  };

  it('starts every line at one visual line', () => {
    const m = new LineMap();
    m.reset(4);
    expect(m.before(4)).toBe(4);
    expect(m.length).toBe(4);
  });

  it('adds up the visual lines above a line', () => {
    const m = map([1, 3, 1, 2]);
    expect([0, 1, 2, 3, 4].map((i) => m.before(i))).toEqual([0, 1, 4, 5, 7]);
    expect(m.before(99)).toBe(7);
  });

  it('finds the line that holds a visual line', () => {
    const m = map([1, 3, 1, 2]);
    expect([-1, 0, 1, 3, 4, 5, 6, 7, 99].map((v) => m.lineAt(v))).toEqual([0, 0, 1, 1, 2, 3, 3, 3, 3]);
    expect(new LineMap().lineAt(5)).toBe(0);
  });

  it('follows an insert and a delete, counting new lines as one', () => {
    const m = map([1, 3, 1, 2]);
    m.splice(1, 1, 3);
    expect(m.length).toBe(6);
    // Two new lines at 1, then the 3-row line, the 1-row line and the 2-row line.
    expect([0, 1, 2, 3, 4, 5, 6].map((i) => m.before(i))).toEqual([0, 1, 2, 3, 6, 7, 9]);
    m.splice(0, 3, 0);
    expect(m.length).toBe(3);
    expect(m.before(3)).toBe(6);
  });

  it('ignores a count that is out of range or unchanged', () => {
    const m = map([1, 2]);
    m.set(5, 9);
    m.set(0, 1);
    expect(m.before(2)).toBe(3);
  });
});

describe('countLines', () => {
  it('counts one line per div by its height, and clears the box', () => {
    const host = document.createElement('div');
    document.body.append(host);
    Object.defineProperty(host, 'offsetHeight', { value: 0 });
    const proto = HTMLElement.prototype as unknown as Record<string, unknown>;
    Object.defineProperty(HTMLElement.prototype, 'offsetHeight', {
      configurable: true,
      get(this: HTMLElement) {
        return Math.ceil((this.textContent ?? '').length / 5) * 20;
      },
    });
    try {
      // Empty lines are one line (the box gives them their height with min-height).
      expect(countLines(host, ['abc', 'abcdefg', '', 'x'.repeat(11)], 0, 4, 200, 20)).toEqual([1, 2, 1, 3]);
      expect(countLines(host, ['a', 'b', 'abcdefg'], 1, 3, 200, 20)).toEqual([1, 2]);
      expect(host.textContent).toBe('');
      expect(host.style.width).toBe('200px');
    } finally {
      delete proto.offsetHeight;
      host.remove();
    }
  });
});
