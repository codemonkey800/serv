import { describe, expect, it } from 'vitest';
import { runBatch } from './batch';

/** A worker the test finishes by hand, so it can see what has started. */
function held() {
  const started: number[] = [];
  const open = new Map<number, { ok: () => void; fail: (e: Error) => void }>();
  let most = 0;
  const worker = (n: number) =>
    new Promise<void>((resolve, reject) => {
      started.push(n);
      const end = (then: () => void) => () => {
        open.delete(n);
        then();
      };
      open.set(n, { ok: end(resolve), fail: (e) => end(() => reject(e))() });
      most = Math.max(most, open.size);
    });
  return { started, open, worker, most: () => most };
}

const tick = () => new Promise((r) => setTimeout(r, 0));
const ten = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

describe('runBatch', () => {
  it('runs at most 4 at once and returns the results in order, whatever finishes first', async () => {
    const h = held();
    const done: number[] = [];
    const out = runBatch(ten, h.worker, { onProgress: (n) => done.push(n) });
    await tick();
    expect(h.started).toEqual([0, 1, 2, 3]);
    while (h.open.size) {
      // The newest first.
      [...h.open.values()].at(-1)!.ok();
      await tick();
    }
    const results = await out;
    expect(h.most()).toBe(4);
    expect(results.map((r) => r.item)).toEqual(ten);
    expect(results.every((r) => r.status === 'ok')).toBe(true);
    expect(done).toEqual(ten.map((n) => n + 1));
  });

  it('keeps going after a failure, a thrown one included, and never rejects', async () => {
    const results = await runBatch([1, 2, 3], (n) => {
      if (n === 1) throw new Error('thrown');
      return n === 2 ? Promise.reject(new Error('rejected')) : Promise.resolve();
    });
    expect(results.map((r) => r.status)).toEqual(['failed', 'failed', 'ok']);
    expect((results[1].error as Error).message).toBe('rejected');
  });

  it('starts nothing new after an abort, lets the running ones finish and skips the rest', async () => {
    const h = held();
    const ctrl = new AbortController();
    const out = runBatch(ten, h.worker, { signal: ctrl.signal, concurrency: 2 });
    await tick();
    ctrl.abort();
    h.open.get(0)!.ok();
    h.open.get(1)!.fail(new Error('no'));
    const results = await out;
    expect(h.started).toEqual([0, 1]);
    expect(results.map((r) => r.status)).toEqual(['ok', 'failed', ...Array(8).fill('skipped')]);
  });

  it('resolves with nothing for no items', async () => {
    expect(await runBatch([], () => Promise.resolve())).toEqual([]);
  });
});
