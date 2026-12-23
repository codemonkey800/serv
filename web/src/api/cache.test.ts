import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { list, ListingCache } from './cache';
import { info, currentInfo, resetInfo } from './info';
import type { Info, Listing } from './types';

const L = (path: string): Listing => ({ path, parent: '/', can: ['read'], writable: false, entries: [] });

describe('ListingCache', () => {
  it('evicts the least recently used folder beyond 20', () => {
    const c = new ListingCache();
    for (let i = 0; i < 20; i++) c.set(`/d${i}/`, false, L(`/d${i}/`));
    expect(c.size).toBe(20);
    c.get('/d0/'); // touch: d1 is now the oldest
    c.set('/d20/', false, L('/d20/'));
    expect(c.size).toBe(20);
    expect(c.get('/d0/')).toBeDefined();
    expect(c.get('/d1/')).toBeUndefined();
    expect(c.get('/d20/')).toBeDefined();
  });

  it('re-setting a key does not grow or evict', () => {
    const c = new ListingCache(2);
    c.set('/a/', false, L('/a/'));
    c.set('/b/', false, L('/b/'));
    c.set('/a/', false, L('/a/'));
    expect(c.size).toBe(2);
    expect(c.get('/b/')).toBeDefined();
  });

  it('keeps hidden and visible listings apart; invalidate drops both', () => {
    const c = new ListingCache();
    c.set('/a/', false, L('v'));
    c.set('/a/', true, L('h'));
    expect(c.get('/a/', false)?.path).toBe('v');
    expect(c.get('/a/', true)?.path).toBe('h');
    c.invalidate('/a'); // trailing slash is optional
    expect(c.get('/a/', false)).toBeUndefined();
    expect(c.get('/a/', true)).toBeUndefined();
  });

  it('invalidate leaves other folders', () => {
    const c = new ListingCache();
    c.set('/a/', false, L('a'));
    c.set('/b/', false, L('b'));
    c.invalidate('/a/');
    expect(c.get('/b/')).toBeDefined();
  });

  describe('list()', () => {
    afterEach(() => vi.unstubAllGlobals());

    it('fetches once, then serves from the cache until invalidated', async () => {
      const f = vi.fn(async () => new Response(JSON.stringify(L('/x/')), { status: 200 }));
      vi.stubGlobal('fetch', f);
      const c = new ListingCache();
      await list('/x/', {}, undefined, c);
      await list('/x/', {}, undefined, c);
      expect(f).toHaveBeenCalledTimes(1);
      await list('/x/', { hidden: true }, undefined, c);
      expect(f).toHaveBeenCalledTimes(2);
      c.invalidate('/x/');
      await list('/x/', {}, undefined, c);
      expect(f).toHaveBeenCalledTimes(3);
    });

    it('does not cache failures', async () => {
      const f = vi
        .fn()
        .mockResolvedValueOnce(new Response('{"error":"not_found","message":"x"}', { status: 404 }))
        .mockResolvedValueOnce(new Response(JSON.stringify(L('/x/')), { status: 200 }));
      vi.stubGlobal('fetch', f);
      const c = new ListingCache();
      await expect(list('/x/', {}, undefined, c)).rejects.toMatchObject({ code: 'not_found' });
      expect((await list('/x/', {}, undefined, c)).path).toBe('/x/');
    });
  });
});

describe('info()', () => {
  const data: Info = {
    version: '1',
    rootName: 'r',
    writable: true,
    can: ['read', 'upload', 'mkdir', 'rename', 'delete'],
    auth: false,
    user: null,
    signIn: null,
    tls: false,
    liveReload: false,
    thumbs: true,
    readme: true,
    ffmpeg: false,
    lanUrls: [],
    maxUpload: null,
    maxEdit: 1048576,
    trashExpiry: null,
    uploadExpiry: 86400,
    file: null,
  };
  beforeEach(() => resetInfo());
  afterEach(() => vi.unstubAllGlobals());

  it('is fetched once and cached', async () => {
    const f = vi.fn(async () => new Response(JSON.stringify(data), { status: 200 }));
    vi.stubGlobal('fetch', f);
    const [a, b] = await Promise.all([info(), info()]);
    expect(a).toEqual(data);
    expect(b).toBe(a);
    await info();
    expect(f).toHaveBeenCalledTimes(1);
    expect(currentInfo()?.rootName).toBe('r');
  });

  it('retries after a failure', async () => {
    const f = vi
      .fn()
      .mockRejectedValueOnce(new TypeError('down'))
      .mockResolvedValueOnce(new Response(JSON.stringify(data), { status: 200 }));
    vi.stubGlobal('fetch', f);
    await expect(info()).rejects.toMatchObject({ code: 'network' });
    expect((await info()).version).toBe('1');
    expect(f).toHaveBeenCalledTimes(2);
  });
});
