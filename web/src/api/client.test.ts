import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  downloadUrl,
  fetchList,
  fileHash,
  mkdir,
  move,
  remove,
  rename,
  search,
  subtitles,
  thumbUrl,
  upload,
  vttUrl,
  zipEntryUrl,
  zipList,
  livereloadUrl,
  folderSize,
  meta,
} from './client';
import { setPrefixForTest } from '../app/prefix';
import { ApiError } from './error';
import { UI_HEADERS } from './client';

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

function stubFetch(res: Response | (() => Response)) {
  const f = vi.fn(async () => (typeof res === 'function' ? res() : res.clone()));
  vi.stubGlobal('fetch', f);
  return f;
}
type Call = [string, RequestInit];
const lastCall = (f: ReturnType<typeof stubFetch>) => f.mock.calls.at(-1) as unknown as Call;
const lastUrl = (f: ReturnType<typeof stubFetch>) => lastCall(f)[0];
const lastInit = (f: ReturnType<typeof stubFetch>) => lastCall(f)[1];

afterEach(() => vi.unstubAllGlobals());

describe('UI header', () => {
  const header = (f: ReturnType<typeof stubFetch>) => (lastInit(f).headers as Record<string, string>)['X-Serv-UI'];

  it('is X-Serv-UI: 1', () => expect(UI_HEADERS).toEqual({ 'X-Serv-UI': '1' }));

  it('goes on read requests', async () => {
    const f = stubFetch(json({}));
    await fetchList('/');
    expect(header(f)).toBe('1');
  });

  it('goes on write requests next to the caller\'s headers', async () => {
    const f = stubFetch(json({}));
    await mkdir('/', 'x');
    expect(header(f)).toBe('1');
    expect((lastInit(f).headers as Record<string, string>)['X-Serv-Write']).toBe('1');
  });

  it('goes on uploads and hash requests', async () => {
    const f = stubFetch(json({}));
    await upload('/', 'a.txt', new Blob(['x']));
    expect(header(f)).toBe('1');
    stubFetch(new Response('a'.repeat(64), { headers: { 'Content-Type': 'text/plain' } }));
    const g = stubFetch(new Response('a'.repeat(64), { headers: { 'Content-Type': 'text/plain' } }));
    await fileHash('/a.txt');
    expect(header(g)).toBe('1');
  });
});

describe('error mapping', () => {
  it.each([
    [400, 'bad_request'],
    [401, 'unauthorized'],
    [403, 'forbidden'],
    [404, 'not_found'],
    [409, 'conflict'],
    [413, 'too_large'],
    [415, 'unsupported'],
    [501, 'not_implemented'],
  ])('maps the JSON error code for status %i', async (status, code) => {
    stubFetch(json({ error: code, message: `msg ${code}` }, status));
    const err = await fetchList('/').catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err.code).toBe(code);
    expect(err.status).toBe(status);
    expect(err.message).toBe(`msg ${code}`);
  });

  it('keeps write_disabled distinct from forbidden (both 403)', async () => {
    stubFetch(json({ error: 'write_disabled', message: 'nope' }, 403));
    const err = await mkdir('/', 'x').catch((e) => e);
    expect(err.code).toBe('write_disabled');
  });

  it('falls back to the status when the body is not the error shape', async () => {
    stubFetch(new Response('<html>oops</html>', { status: 404 }));
    const err = await meta('/x').catch((e) => e);
    expect(err.code).toBe('not_found');
    expect(err.status).toBe(404);

    stubFetch(new Response('boom', { status: 500 }));
    const err2 = await meta('/x').catch((e) => e);
    expect(err2.code).toBe('unknown');
    expect(err2.status).toBe(500);
  });

  it('maps a 405 to bad_request', async () => {
    stubFetch(json({ error: 'bad_request', message: 'method' }, 405));
    expect((await fetchList('/').catch((e) => e)).code).toBe('bad_request');
  });

  it('maps a network failure to code network', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new TypeError('Failed to fetch')));
    const err = await fetchList('/').catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err.code).toBe('network');
    expect(err.status).toBe(0);
  });

  it('passes an abort through untouched', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new DOMException('aborted', 'AbortError')));
    const err = await fetchList('/').catch((e) => e);
    expect(err).not.toBeInstanceOf(ApiError);
    expect(err.name).toBe('AbortError');
  });

  it('rejects a 200 with a non-JSON body as unknown', async () => {
    stubFetch(new Response('not json', { status: 200 }));
    expect((await fetchList('/').catch((e) => e)).code).toBe('unknown');
  });
});

describe('requests', () => {
  it('list encodes the path and sends hidden=1 only when set', async () => {
    const listing = { path: '/a b/', parent: '/', writable: false, entries: [] };
    const f = stubFetch(json(listing));
    const ac = new AbortController();
    expect(await fetchList('/a b/#c/', { hidden: true }, ac.signal)).toEqual(listing);
    expect(lastUrl(f)).toBe('/__serv/api/list?path=/a%20b/%23c/&hidden=1');
    expect(lastInit(f).signal).toBe(ac.signal);
    await fetchList('/');
    expect(lastUrl(f)).toBe('/__serv/api/list?path=/');
  });

  it('search sends q, scope, limit and hidden', async () => {
    const f = stubFetch(json({ results: [], truncated: false, indexing: false }));
    await search('a&b', { path: '/x y/', limit: 5, hidden: true });
    expect(lastUrl(f)).toBe('/__serv/api/search?q=a%26b&path=/x%20y/&limit=5&hidden=1');
  });

  it('size, meta, subtitles and zip list hit their routes', async () => {
    const f = stubFetch(json({}));
    await folderSize('/d/');
    expect(lastUrl(f)).toBe('/__serv/api/size?path=/d/');
    await meta('/p.jpg');
    expect(lastUrl(f)).toBe('/__serv/api/meta?path=/p.jpg');
    await subtitles('/v.mp4');
    expect(lastUrl(f)).toBe('/__serv/api/subtitles?path=/v.mp4');
    await zipList('/a.zip');
    expect(lastUrl(f)).toBe('/__serv/api/zip/list?path=/a.zip');
    await zipList('/a.zip', 'dir one/');
    expect(lastUrl(f)).toBe('/__serv/api/zip/list?path=/a.zip&prefix=dir%20one%2F');
  });

  it('builds byte-route URLs', () => {
    expect(zipEntryUrl('/a b.zip', 'd/é.txt')).toBe('/__serv/zip/entry?path=/a%20b.zip&entry=d%2F%C3%A9.txt');
    expect(thumbUrl('/p.jpg', 256)).toBe('/__serv/thumb?path=/p.jpg&size=256');
    expect(vttUrl('/s.srt')).toBe('/__serv/vtt?path=/s.srt');
    expect(downloadUrl('/d/')).toBe('/__serv/download?path=/d/');
    expect(downloadUrl('/d/', 'zip')).toBe('/__serv/download?path=/d/');
    expect(downloadUrl('/d/', 'tar')).toBe('/__serv/download?path=/d/&format=tar');
    expect(downloadUrl('/d/', 'tar.gz')).toBe('/__serv/download?path=/d/&format=tar.gz');
  });

  describe('fileHash', () => {
    const digest = 'ab'.repeat(32);

    it('fetches the segment-encoded path with ?hash and passes the signal', async () => {
      const f = stubFetch(new Response(digest));
      const ac = new AbortController();
      expect(await fileHash('/a b/c#d.iso', ac.signal)).toBe(digest);
      expect(lastUrl(f)).toBe('/a%20b/c%23d.iso?hash');
      expect(lastInit(f).signal).toBe(ac.signal);
    });

    it('accepts a trailing newline', async () => {
      stubFetch(new Response(digest + '\n'));
      expect(await fileHash('/x')).toBe(digest);
    });

    it('rejects a non-digest body as unknown', async () => {
      stubFetch(new Response('<!doctype html><html></html>', { status: 200 }));
      const err = await fileHash('/x').catch((e) => e);
      expect(err).toBeInstanceOf(ApiError);
      expect(err.code).toBe('unknown');
    });

    it('rejects an uppercase or wrong-length digest', async () => {
      stubFetch(new Response(digest.toUpperCase()));
      expect((await fileHash('/x').catch((e) => e)).code).toBe('unknown');
      stubFetch(new Response(digest.slice(1)));
      expect((await fileHash('/x').catch((e) => e)).code).toBe('unknown');
    });

    it('rejects an oversized or non-text response without reading the body', async () => {
      const cancel = vi.fn(async () => {});
      const body = { cancel } as unknown as ReadableStream;
      const text = vi.fn(async () => digest);
      const res = (headers: Record<string, string>) =>
        ({ ok: true, status: 200, headers: new Headers(headers), body, text }) as unknown as Response;
      stubFetch(() => res({ 'Content-Length': '1000000000', 'Content-Type': 'text/plain' }));
      expect((await fileHash('/x').catch((e) => e)).code).toBe('unknown');
      expect(cancel).toHaveBeenCalledTimes(1);
      stubFetch(() => res({ 'Content-Type': 'text/html' }));
      expect((await fileHash('/x').catch((e) => e)).code).toBe('unknown');
      expect(cancel).toHaveBeenCalledTimes(2);
      expect(text).not.toHaveBeenCalled();
    });

    it('accepts a text/plain digest with a small Content-Length', async () => {
      stubFetch(
        new Response(digest, { headers: { 'Content-Type': 'text/plain; charset=utf-8', 'Content-Length': '64' } }),
      );
      expect(await fileHash('/x')).toBe(digest);
    });

    it('maps a 404 JSON error to not_found', async () => {
      stubFetch(json({ error: 'not_found', message: 'gone' }, 404));
      expect((await fileHash('/x').catch((e) => e)).code).toBe('not_found');
    });
  });

  it('write routes send X-Serv-Write and JSON bodies', async () => {
    const f = stubFetch(json({ name: 'n' }));
    await mkdir('/d/', 'n');
    expect(lastUrl(f)).toBe('/__serv/api/fs/mkdir');
    expect(lastInit(f).method).toBe('POST');
    expect((lastInit(f).headers as Record<string, string>)['X-Serv-Write']).toBe('1');
    expect(JSON.parse(lastInit(f).body as string)).toEqual({ path: '/d/', name: 'n' });

    await rename('/d/n', 'm');
    expect(JSON.parse(lastInit(f).body as string)).toEqual({ path: '/d/n', newName: 'm' });

    await move('/d/m', '/e/');
    expect(lastUrl(f)).toBe('/__serv/api/fs/move');
    expect(lastInit(f).method).toBe('POST');
    expect((lastInit(f).headers as Record<string, string>)['X-Serv-Write']).toBe('1');
    expect(JSON.parse(lastInit(f).body as string)).toEqual({ path: '/d/m', dest: '/e/' });

    stubFetch(json({ ok: true }));
    expect(await remove('/d/m', true)).toEqual({ ok: true });
  });

  it('upload PUTs the raw body with onConflict=overwrite', async () => {
    const f = stubFetch(json({ name: 'a.txt' }));
    const body = new Blob(['hi']);
    await upload('/d/', 'sub/a b.txt', body, { onConflict: 'overwrite' });
    expect(lastUrl(f)).toBe('/__serv/api/fs/upload?path=/d/&name=sub%2Fa%20b.txt&onConflict=overwrite');
    expect(lastInit(f).method).toBe('PUT');
    expect(lastInit(f).body).toBe(body);
    expect((lastInit(f).headers as Record<string, string>)['X-Serv-Write']).toBe('1');
  });

  it('upload sends onConflict=rename, and nothing for fail', async () => {
    const f = stubFetch(json({ name: 'a (1).txt' }));
    await upload('/d/', 'a.txt', new Blob(['hi']), { onConflict: 'rename' });
    expect(lastUrl(f)).toBe('/__serv/api/fs/upload?path=/d/&name=a.txt&onConflict=rename');
    await upload('/d/', 'a.txt', new Blob(['hi']), { onConflict: 'fail' });
    expect(lastUrl(f)).toBe('/__serv/api/fs/upload?path=/d/&name=a.txt');
  });
});

describe('under a path prefix', () => {
  afterEach(() => setPrefixForTest(null));

  it('prefixes every /__serv/ URL and leaves path= root-relative', async () => {
    setPrefixForTest('/files');
    const f = stubFetch(json({}));
    await fetchList('/a b/', { hidden: true });
    expect(lastUrl(f)).toBe('/files/__serv/api/list?path=/a%20b/&hidden=1');
    await mkdir('/d/', 'n');
    expect(lastUrl(f)).toBe('/files/__serv/api/fs/mkdir');
    await move('/d/n', '/e/');
    expect(lastUrl(f)).toBe('/files/__serv/api/fs/move');
    expect(JSON.parse(lastInit(f).body as string)).toEqual({ path: '/d/n', dest: '/e/' });
    await upload('/d/', 'a.txt', new Blob(['x']));
    expect(lastUrl(f)).toBe('/files/__serv/api/fs/upload?path=/d/&name=a.txt');
    expect(zipEntryUrl('/a.zip', 'x')).toBe('/files/__serv/zip/entry?path=/a.zip&entry=x');
    expect(thumbUrl('/p.jpg', 128)).toBe('/files/__serv/thumb?path=/p.jpg&size=128');
    expect(vttUrl('/s.srt')).toBe('/files/__serv/vtt?path=/s.srt');
    expect(downloadUrl('/d/')).toBe('/files/__serv/download?path=/d/');
    expect(livereloadUrl()).toBe('/files/__serv/livereload');
    expect(downloadUrl('/d/', 'tar.gz')).toBe('/files/__serv/download?path=/d/&format=tar.gz');
  });

  it('puts the prefix in front of the file path for fileHash', async () => {
    setPrefixForTest('/files');
    const f = stubFetch(new Response('ab'.repeat(32)));
    await fileHash('/a b/c.iso');
    expect(lastUrl(f)).toBe('/files/a%20b/c.iso?hash');
  });
});
