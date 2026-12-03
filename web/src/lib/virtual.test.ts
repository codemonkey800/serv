import { createRoot, flush } from 'solid-js';
import { describe, expect, it } from 'vitest';
import { createVirtualizer } from './virtual';

const el = document.createElement('div');
const base = {
  getScrollElement: () => el,
  initialRect: { width: 800, height: 600 },
  observeElementRect: (_: unknown, cb: (r: { width: number; height: number }) => void) => {
    cb({ width: 800, height: 600 });
    return () => {};
  },
  observeElementOffset: (_: unknown, cb: (o: number, scrolling: boolean) => void) => {
    cb(0, false);
    return () => {};
  },
};

describe('createVirtualizer', () => {
  it('renders far fewer than 20,000 rows', () => {
    createRoot((dispose) => {
      const v = createVirtualizer(() => ({ ...base, count: 20_000, estimateSize: () => 42, overscan: 5 }));
      flush();
      const n = v.items().length;
      expect(n).toBeGreaterThan(0);
      expect(n).toBeLessThan(40);
      expect(v.totalSize()).toBe(20_000 * 42);
      dispose();
    });
  });

  it('follows a changing count reactively', async () => {
    const { createSignal } = await import('solid-js');
    const [count, setCount] = createSignal(3);
    let v!: ReturnType<typeof createVirtualizer>;
    const dispose = createRoot((d) => {
      v = createVirtualizer(() => ({ ...base, count: count(), estimateSize: () => 50 }));
      return d;
    });
    flush();
    expect(v.items().length).toBe(3);
    setCount(1000);
    flush();
    expect(v.items().length).toBeLessThan(40);
    expect(v.totalSize()).toBe(50_000);
    dispose();
  });

  it('supports grid lanes', () => {
    createRoot((dispose) => {
      const v = createVirtualizer(() => ({ ...base, count: 10_000, lanes: 4, estimateSize: () => 100, overscan: 2 }));
      flush();
      const items = v.items();
      expect(items.length).toBeLessThan(80);
      expect(new Set(items.map((i) => i.lane))).toEqual(new Set([0, 1, 2, 3]));
      expect(v.totalSize()).toBe(2500 * 100);
      dispose();
    });
  });

  it('measures dynamic row heights', () => {
    let v!: ReturnType<typeof createVirtualizer>;
    const dispose = createRoot((d) => {
      v = createVirtualizer(() => ({ ...base, count: 100, estimateSize: () => 40 }));
      return d;
    });
    flush();
    // What measureElement does once a row reports its real height.
    v.virtualizer.resizeItem(0, 100);
    flush();
    expect(v.items()[0].size).toBe(100);
    expect(v.totalSize()).toBe(99 * 40 + 100);
    dispose();
  });
});
