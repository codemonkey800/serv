import { describe, expect, it } from 'vitest';
import { gutterWidth, scrollbarWidth, syncScroll } from './sync';

describe('gutterWidth', () => {
  it.each([
    [0, 1],
    [9, 1],
    [10, 2],
    [999, 3],
    [20_000, 5],
  ])('%i lines take %i digits', (count, digits) => {
    expect(gutterWidth(count)).toBe(`max(64px, calc(${digits}ch + 28px))`);
  });
});

describe('syncScroll', () => {
  const field = (scrollTop: number, scrollLeft: number) => {
    const f = document.createElement('textarea');
    Object.defineProperty(f, 'scrollTop', { value: scrollTop });
    Object.defineProperty(f, 'scrollLeft', { value: scrollLeft });
    return f;
  };

  it('moves the rows opposite to the field scroll', () => {
    const rows = document.createElement('div');
    syncScroll(field(120, 35), rows);
    expect(rows.style.transform).toBe('translate(-35px, -120px)');
  });

  it('writes a zero offset too', () => {
    const rows = document.createElement('div');
    syncScroll(field(0, 0), rows);
    expect(rows.style.transform).toMatch(/^translate\(0px(, 0px)?\)$/);
  });
});

describe('scrollbarWidth', () => {
  const sized = (offsetWidth: number, clientWidth: number) => {
    const el = document.createElement('textarea');
    Object.defineProperty(el, 'offsetWidth', { value: offsetWidth });
    Object.defineProperty(el, 'clientWidth', { value: clientWidth });
    return el;
  };

  it('is the difference between the two widths', () => {
    expect(scrollbarWidth(sized(500, 485))).toBe(15);
  });

  it('is 0 without a scrollbar and never negative', () => {
    expect(scrollbarWidth(sized(500, 500))).toBe(0);
    expect(scrollbarWidth(sized(480, 500))).toBe(0);
  });
});
