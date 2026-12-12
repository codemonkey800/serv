import { afterEach, describe, expect, it } from 'vitest';
import { gutterWidth, measurePitch, rowWindow, scrollbarWidth, syncScroll } from './sync';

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

  it('puts the first drawn row where its line is when the layer holds a window', () => {
    const rows = document.createElement('div');
    syncScroll(field(120, 35), rows, 1000);
    expect(rows.style.transform).toBe('translate(-35px, 880px)');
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

describe('measurePitch', () => {
  const proto = HTMLTextAreaElement.prototype;
  const original = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollHeight')!;
  afterEach(() => {
    delete (proto as unknown as Record<string, unknown>).scrollHeight;
    Object.defineProperty(Element.prototype, 'scrollHeight', original);
  });

  it('is the height one line adds, whatever the padding', () => {
    // 20px of padding that does not scale, and 23.8px a line, rounded the way scrollHeight is.
    Object.defineProperty(proto, 'scrollHeight', {
      configurable: true,
      get(this: HTMLTextAreaElement) {
        return Math.round(20 + this.value.split('\n').length * 23.8);
      },
    });
    const field = document.createElement('textarea');
    document.body.append(field);
    expect(measurePitch(field)).toBeCloseTo(23.8, 3);
    field.remove();
    expect(document.querySelector('textarea')).toBeNull();
  });

  it('is 0 where nothing is laid out', () => {
    const field = document.createElement('textarea');
    document.body.append(field);
    expect(measurePitch(field)).toBe(0);
    field.remove();
  });
});

describe('rowWindow', () => {
  it('covers the view and as many rows again on each side', () => {
    expect(rowWindow(100, 120, 5000, null)).toEqual({ start: 70, end: 150 });
  });

  it('is clamped to the list', () => {
    expect(rowWindow(0, 20, 5000, null)).toEqual({ start: 0, end: 50 });
    expect(rowWindow(4949, 4970, 5000, null)).toEqual({ start: 4919, end: 5000 });
    expect(rowWindow(9000, 9100, 5000, null)).toEqual({ start: 4970, end: 5000 });
  });

  it('keeps the window while the view is still well inside it', () => {
    const cur = { start: 70, end: 150 };
    expect(rowWindow(105, 125, 5000, cur)).toBe(cur);
  });

  it('moves the window when the view nears its edge, or the list shrinks under it', () => {
    const cur = { start: 70, end: 150 };
    expect(rowWindow(150, 170, 5000, cur)).not.toBe(cur);
    expect(rowWindow(100, 120, 100, cur).end).toBe(100);
  });
});
