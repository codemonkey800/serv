import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiError } from '../api/error';
import { entry } from './testutil';
import {
  README_MAX,
  ReadmeTooLarge,
  findReadme,
  loadReadme,
  readmeOpen,
  resetReadme,
  setReadmeOpen,
} from './readme';

const d = '/';
const file = (name: string, over = {}) => entry(d, name, 'text', over);
const found = (names: string[]) => findReadme(names.map((n) => file(n)))?.entry.name ?? null;

beforeEach(() => {
  localStorage.clear();
  resetReadme();
});
afterEach(() => {
  vi.unstubAllGlobals();
});

describe('findReadme', () => {
  it('prefers README.md, markdown, mdx, txt, then the bare name', () => {
    const order = ['README.md', 'README.markdown', 'README.mdx', 'README.txt', 'README'];
    for (let i = 0; i < order.length; i++) {
      // Every name from i on is present, listed in reverse: the earliest one wins.
      expect(found(order.slice(i).reverse())).toBe(order[i]);
    }
  });

  it('reports the format', () => {
    expect(findReadme([file('README.mdx')])?.format).toBe('markdown');
    expect(findReadme([file('readme.markdown')])?.format).toBe('markdown');
    expect(findReadme([file('README.txt')])?.format).toBe('text');
    expect(findReadme([file('README')])?.format).toBe('text');
  });

  it('matches case-insensitively', () => {
    expect(found(['readme.md'])).toBe('readme.md');
    expect(found(['Readme.TXT'])).toBe('Readme.TXT');
    expect(found(['ReadMe'])).toBe('ReadMe');
    expect(found(['README.MD', 'readme.txt'])).toBe('README.MD');
  });

  it('breaks a case tie with plain string order', () => {
    expect(found(['readme.md', 'Readme.md', 'README.md'])).toBe('README.md');
    expect(found(['readme.md', 'Readme.md'])).toBe('Readme.md');
    expect(found(['readme', 'Readme'])).toBe('Readme');
  });

  it('ignores names that are not a README', () => {
    const names = ['README.rst', '.README.md', 'readme.md.bak', 'NOTREADME.md', 'README.md~', 'my README.md', 'index.md'];
    expect(found(names)).toBeNull();
  });

  it('ignores a folder named README.md', () => {
    const dir = entry(d, 'README.md', 'directory');
    expect(findReadme([dir])).toBeNull();
    expect(findReadme([dir, file('README.txt')])?.entry.name).toBe('README.txt');
  });

  it('finds nothing in what it is given when there is no README', () => {
    expect(findReadme([])).toBeNull();
    expect(found(['a.md', 'b.txt'])).toBeNull();
  });
});

describe('readmeOpen', () => {
  it('is open by default', () => {
    expect(readmeOpen()).toBe(true);
  });

  it('persists a collapse across a reset', () => {
    setReadmeOpen(false);
    flush();
    expect(readmeOpen()).toBe(false);
    expect(localStorage.getItem('serv:readme')).toBe('0');
    resetReadme();
    flush();
    expect(readmeOpen()).toBe(false);
    setReadmeOpen(true);
    flush();
    expect(localStorage.getItem('serv:readme')).toBe('1');
    resetReadme();
    flush();
    expect(readmeOpen()).toBe(true);
  });

  it('survives blocked storage', () => {
    const set = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('blocked');
    });
    expect(() => setReadmeOpen(false)).not.toThrow();
    flush();
    expect(readmeOpen()).toBe(false);
    set.mockRestore();
  });
});

describe('loadReadme', () => {
  const stub = (body: string | (() => Response) = '# hi') => {
    const fn = vi.fn(async () => (typeof body === 'string' ? new Response(body) : body()));
    vi.stubGlobal('fetch', fn);
    return fn;
  };
  const md = (over = {}) => entry('/docs/', 'README.md', 'markdown', { size: 4, mtime: 1, ...over });

  it('fetches the encoded raw path', async () => {
    const fn = stub();
    const e = entry('/a b/', 'README.md', 'markdown', { size: 4 });
    expect(e.path).toBe('/a b/README.md');
    await expect(loadReadme(e)).resolves.toBe('# hi');
    expect(fn).toHaveBeenCalledTimes(1);
    expect(String((fn.mock.calls[0] as unknown[])[0])).toBe('/a%20b/README.md');
  });

  it('fetches once for the same entry', async () => {
    const fn = stub();
    expect(await loadReadme(md())).toBe('# hi');
    expect(await loadReadme(md())).toBe('# hi');
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it('fetches again for a new mtime or size', async () => {
    const fn = stub();
    await loadReadme(md());
    await loadReadme(md({ mtime: 2 }));
    expect(fn).toHaveBeenCalledTimes(2);
    await loadReadme(md({ mtime: 2, size: 9 }));
    expect(fn).toHaveBeenCalledTimes(3);
    await loadReadme(md({ mtime: 2, size: 9 }));
    expect(fn).toHaveBeenCalledTimes(3);
  });

  it('forgets the oldest of 8', async () => {
    const fn = stub();
    for (let i = 0; i < 9; i++) await loadReadme(md({ path: `/d${i}/README.md` }));
    expect(fn).toHaveBeenCalledTimes(9);
    await loadReadme(md({ path: '/d8/README.md' }));
    expect(fn).toHaveBeenCalledTimes(9);
    await loadReadme(md({ path: '/d0/README.md' }));
    expect(fn).toHaveBeenCalledTimes(10);
  });

  it('does not cache a failure', async () => {
    let n = 0;
    const fn = stub(() => (n++ === 0 ? new Response('no', { status: 500 }) : new Response('ok')));
    await expect(loadReadme(md())).rejects.toBeInstanceOf(ApiError);
    await expect(loadReadme(md())).resolves.toBe('ok');
    expect(fn).toHaveBeenCalledTimes(2);
  });

  it('never fetches an entry over the cap', async () => {
    const fn = stub();
    const err = await loadReadme(md({ size: README_MAX + 1 })).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ReadmeTooLarge);
    expect((err as ReadmeTooLarge).size).toBe(README_MAX + 1);
    expect(fn).not.toHaveBeenCalled();
  });

  it('accepts exactly the cap', async () => {
    stub('x'.repeat(README_MAX));
    await expect(loadReadme(md({ size: README_MAX }))).resolves.toHaveLength(README_MAX);
  });

  it('rejects text over the cap even when the listing said it was small, and does not cache it', async () => {
    const fn = stub('x'.repeat(README_MAX + 1));
    await expect(loadReadme(md({ size: 10 }))).rejects.toBeInstanceOf(ReadmeTooLarge);
    await expect(loadReadme(md({ size: 10 }))).rejects.toBeInstanceOf(ReadmeTooLarge);
    expect(fn).toHaveBeenCalledTimes(2);
  });
});
