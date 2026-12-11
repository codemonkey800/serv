import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { entry } from '../browser/testutil';
import { TEXT_PRELOAD_MAX, clearPreloads, preload, preloadedText } from './preload';

describe('text preload', () => {
  let fetchFn: ReturnType<typeof vi.fn>;
  beforeEach(() => {
    clearPreloads();
    fetchFn = vi.fn(async () => new Response('body'));
    vi.stubGlobal('fetch', fetchFn);
  });
  afterEach(() => vi.unstubAllGlobals());

  it('fetches a small text sibling into the cache', async () => {
    const host = document.createElement('div');
    await preload(entry('/d/', 'small.log', 'text', { size: 1024 }), '/d/small.log', host);
    expect(fetchFn).toHaveBeenCalledWith('/d/small.log', { headers: { 'X-Serv-UI': '1' } });
    expect(await preloadedText('/d/small.log')).toBe('body');
  });

  it('skips a text sibling over the size cap, leaving the viewer to fetch it', async () => {
    const host = document.createElement('div');
    const big = entry('/d/', 'server.log', 'text', { size: 2 * 1024 * 1024 * 1024 });
    await preload(big, '/d/server.log', host);
    expect(fetchFn).not.toHaveBeenCalled();
    expect(preloadedText('/d/server.log')).toBeUndefined();
  });

  it('fetches a file exactly at the cap but not one byte over', async () => {
    const host = document.createElement('div');
    await preload(entry('/d/', 'at.json', 'json', { size: TEXT_PRELOAD_MAX }), '/d/at.json', host);
    await preload(entry('/d/', 'over.json', 'json', { size: TEXT_PRELOAD_MAX + 1 }), '/d/over.json', host);
    expect(fetchFn.mock.calls.map((c) => String(c[0]))).toEqual(['/d/at.json']);
  });
});
