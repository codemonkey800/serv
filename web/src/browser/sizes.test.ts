import { describe, expect, it } from 'vitest';
import type { SizeResponse } from '../api/types';
import { SizeQueue } from './sizes';

const tick = () => new Promise((r) => setTimeout(r, 0));

function deferredFetcher() {
  const calls: { path: string; signal: AbortSignal; resolve: (r: SizeResponse) => void }[] = [];
  let active = 0;
  let peak = 0;
  const fetcher = (path: string, signal: AbortSignal) =>
    new Promise<SizeResponse>((resolve, reject) => {
      active++;
      peak = Math.max(peak, active);
      const done = () => active--;
      signal.addEventListener('abort', () => {
        done();
        reject(new DOMException('aborted', 'AbortError'));
      });
      calls.push({
        path,
        signal,
        resolve: (r) => {
          done();
          resolve(r);
        },
      });
    });
  return { calls, fetcher, peak: () => peak };
}

describe('SizeQueue', () => {
  it('runs at most 4 requests at once and caches results', async () => {
    const f = deferredFetcher();
    const q = new SizeQueue(4, f.fetcher);
    for (let i = 0; i < 10; i++) q.want(`/d${i}/`);
    await tick();
    expect(f.calls).toHaveLength(4);
    f.calls[0].resolve({ bytes: 5, files: 1, partial: false });
    await tick();
    expect(f.calls).toHaveLength(5);
    expect(q.get('/d0/')).toEqual({ bytes: 5, files: 1, partial: false });
    while (f.calls.some((c) => !c.signal.aborted)) {
      const open = f.calls.length;
      f.calls.splice(0).forEach((c) => c.resolve({ bytes: 1, files: 1, partial: false }));
      await tick();
      if (f.calls.length === 0 && open === 0) break;
    }
    expect(f.peak()).toBe(4);
    // A cached folder is not fetched again.
    const before = f.calls.length;
    q.want('/d0/');
    await tick();
    expect(f.calls.length).toBe(before);
  });

  it('drops a waiting folder that leaves the screen, and aborts a running one', async () => {
    const f = deferredFetcher();
    const q = new SizeQueue(1, f.fetcher);
    const releaseA = q.want('/a/');
    const releaseB = q.want('/b/');
    await tick();
    expect(f.calls.map((c) => c.path)).toEqual(['/a/']);
    releaseB();
    releaseA();
    expect(f.calls[0].signal.aborted).toBe(true);
    await tick();
    // b was never started, and nothing was cached.
    expect(f.calls.map((c) => c.path)).toEqual(['/a/']);
    expect(q.get('/a/')).toBeUndefined();
  });

  it('records a failure as null', async () => {
    const q = new SizeQueue(4, () => Promise.reject(new Error('boom')));
    q.want('/x/');
    await tick();
    await tick();
    expect(q.get('/x/')).toBeNull();
  });

  it('forgets a size and asks again for a folder that is still on screen', async () => {
    const f = deferredFetcher();
    const q = new SizeQueue(4, f.fetcher);
    q.want('/a/');
    const releaseB = q.want('/b/');
    await tick();
    f.calls.forEach((c) => c.resolve({ bytes: 1, files: 1, partial: false }));
    await tick();
    expect(q.get('/a/')).toBeDefined();
    expect(q.get('/b/')).toBeDefined();
    releaseB();
    f.calls.length = 0;
    q.forget(['/a/', '/b/']);
    expect(q.get('/a/')).toBeUndefined();
    expect(q.get('/b/')).toBeUndefined();
    await tick();
    // Only the folder a row still shows is fetched again.
    expect(f.calls.map((c) => c.path)).toEqual(['/a/']);
    f.calls[0].resolve({ bytes: 9, files: 2, partial: false });
    await tick();
    expect(q.get('/a/')).toEqual({ bytes: 9, files: 2, partial: false });
  });

  it('discards a size that was still loading when it was forgotten', async () => {
    const f = deferredFetcher();
    const q = new SizeQueue(4, f.fetcher);
    q.want('/a/');
    await tick();
    q.forget(['/a/']);
    expect(f.calls[0].signal.aborted).toBe(true);
    await tick();
    expect(f.calls.map((c) => c.path)).toEqual(['/a/', '/a/']);
    expect(q.get('/a/')).toBeUndefined();
  });
});
