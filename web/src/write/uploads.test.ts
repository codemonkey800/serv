import { afterEach, describe, expect, it, vi } from 'vitest';
import { setPrefixForTest } from '../app/prefix';
import type { PickedFile } from './drop';
import { tooLargeMessage, UploadQueue, uploadUrl, xhrSend, type SendRequest, type Transfer } from './uploads';

/** A sender whose requests the test answers by hand. */
function manualSender() {
  const calls: {
    req: SendRequest;
    progress: (n: number) => void;
    state: (resuming: boolean) => void;
    reply: (status: number, body?: unknown) => void;
    aborted: boolean;
  }[] = [];
  const send = vi.fn((req: SendRequest, progress: (n: number) => void, state = (_r: boolean) => {}): Transfer => {
    let ok!: (r: { status: number; body: string }) => void;
    const done = new Promise<{ status: number; body: string }>((r) => (ok = r));
    const call = {
      req,
      progress,
      state,
      aborted: false,
      reply: (status: number, body: unknown = {}) =>
        ok({ status, body: typeof body === 'string' ? body : JSON.stringify(body) }),
    };
    calls.push(call);
    return {
      abort: () => {
        call.aborted = true;
        ok({ status: -1, body: '' });
      },
      done,
    };
  });
  return { send, calls };
}

const tick = () => new Promise((r) => setTimeout(r, 0));
const pick = (...names: string[]): PickedFile[] => names.map((n) => ({ file: new File([n], n), name: n }));
const statuses = (q: UploadQueue) => q.items.map((i) => i.status);

describe('UploadQueue concurrency', () => {
  it('runs at most 3 uploads at once and starts the next as one finishes', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('a', 'b', 'c', 'd', 'e'), '/d/');
    expect(send).toHaveBeenCalledTimes(3);
    expect(statuses(q)).toEqual(['uploading', 'uploading', 'uploading', 'waiting', 'waiting']);
    calls[1].reply(200, { path: '/d/b' });
    await tick();
    expect(send).toHaveBeenCalledTimes(4);
    expect(calls[3].req.name).toBe('d');
    expect(statuses(q)).toEqual(['uploading', 'done', 'uploading', 'uploading', 'waiting']);
    calls[0].reply(200);
    calls[2].reply(200);
    calls[3].reply(200);
    await tick();
    calls[4].reply(200);
    await tick();
    expect(statuses(q).every((s) => s === 'done')).toBe(true);
    expect(q.stats().busy).toBe(false);
  });

  it('tracks per-file and total progress', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add([{ file: new File(['x'.repeat(100)], 'a'), name: 'a' }, { file: new File(['y'.repeat(300)], 'b'), name: 'b' }], '/');
    calls[0].progress(50);
    calls[1].progress(100);
    expect(q.items[0].loaded).toBe(50);
    const s = q.stats();
    expect(s.bytes).toBe(400);
    expect(s.loaded).toBe(150);
    calls[0].reply(200);
    await tick();
    expect(q.stats().loaded).toBe(200);
  });

  it('reports done items and server errors with the server message', async () => {
    const { send, calls } = manualSender();
    const onDone = vi.fn();
    const onError = vi.fn();
    const q = new UploadQueue({ send, onDone, onError });
    q.add(pick('a', 'b', 'c'), '/d/');
    calls[0].reply(200, { name: 'a', path: '/d/a' });
    calls[1].reply(403, { error: 'forbidden', message: 'dotfiles are disabled' });
    calls[2].reply(0, '');
    await tick();
    expect(onDone).toHaveBeenCalledOnce();
    expect(q.items[0].entry?.path).toBe('/d/a');
    expect(q.items[1].error).toBe('dotfiles are disabled');
    expect(q.items[2].error).toMatch(/Network error/);
    expect(onError).toHaveBeenCalledTimes(2);
  });
});

describe('UploadQueue cancel', () => {
  it('aborts one in-flight upload and starts the next waiting one', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    const [a] = q.add(pick('a', 'b', 'c', 'd'), '/');
    q.cancel(a.id);
    expect(calls[0].aborted).toBe(true);
    expect(q.items[0].status).toBe('canceled');
    expect(send).toHaveBeenCalledTimes(4);
    await tick();
    expect(q.items[0].status).toBe('canceled');
  });

  it('cancels a waiting upload without sending it', () => {
    const { send } = manualSender();
    const q = new UploadQueue({ send });
    const items = q.add(pick('a', 'b', 'c', 'd'), '/');
    q.cancel(items[3].id);
    expect(items[3].status).toBe('canceled');
    expect(send).toHaveBeenCalledTimes(3);
  });

  it('cancel all aborts every request and drops the waiting ones', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('a', 'b', 'c', 'd', 'e'), '/');
    q.cancelAll();
    expect(calls.every((c) => c.aborted)).toBe(true);
    await tick();
    expect(statuses(q).every((s) => s === 'canceled')).toBe(true);
    expect(send).toHaveBeenCalledTimes(3);
    expect(q.busy).toBe(false);
  });

  it('retries a failed or canceled upload', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    const [a] = q.add(pick('a'), '/');
    calls[0].reply(500, { message: 'boom' });
    await tick();
    expect(a.status).toBe('failed');
    q.retry(a.id);
    expect(a.status).toBe('uploading');
    calls[1].reply(200);
    await tick();
    expect(a.status).toBe('done');
  });

  it('clear keeps open items only', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send, limit: 1 });
    q.add(pick('a', 'b'), '/');
    calls[0].reply(200);
    await tick();
    q.clear();
    expect(q.items.map((i) => i.name)).toEqual(['b']);
  });
});

describe('UploadQueue conflicts', () => {
  async function conflicted(names = ['photo.jpg']) {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick(...names), '/d/');
    calls.forEach((c) => c.reply(409, { error: 'conflict', message: 'exists' }));
    await tick();
    return { q, send, calls };
  }

  it('a 409 waits for an answer', async () => {
    const { q } = await conflicted();
    expect(q.items[0].status).toBe('conflict');
    expect(q.conflict).toBe(q.items[0]);
    expect(q.busy).toBe(true);
  });

  it('Overwrite resends with onConflict=overwrite', async () => {
    const { q, calls } = await conflicted();
    q.resolve(q.items[0].id, 'overwrite');
    expect(calls[1].req).toMatchObject({ name: 'photo.jpg', onConflict: 'overwrite' });
    calls[1].reply(200);
    await tick();
    expect(q.items[0].status).toBe('done');
  });

  it('Skip, and cancelling a failed item, free the partial on the server', async () => {
    const discard = vi.fn();
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send, discard });
    q.add(pick('photo.jpg', 'b.txt'), '/d/');
    calls[0].reply(409, { error: 'conflict', message: 'exists' });
    calls[1].reply(500, { message: 'boom' });
    await tick();
    expect(discard).not.toHaveBeenCalled();
    q.resolve(q.items[0].id, 'skip');
    expect(discard).toHaveBeenCalledTimes(1);
    expect(discard).toHaveBeenLastCalledWith({ dir: '/d/', name: 'photo.jpg', token: q.items[0].token });
    expect(q.items[1].status).toBe('failed');
    q.cancel(q.items[1].id);
    expect(q.items[1].status).toBe('canceled');
    expect(discard).toHaveBeenLastCalledWith({ dir: '/d/', name: 'b.txt', token: q.items[1].token });
  });

  it('cancelling an item in conflict, and a queue-wide cancel, free the partial too', async () => {
    const discard = vi.fn();
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send, discard });
    q.add(pick('a', 'b'), '/d/');
    calls[0].reply(409, { error: 'conflict', message: 'exists' });
    await tick();
    expect(q.items[0].status).toBe('conflict');
    q.cancelAll();
    // `a` waited on an answer; `b` was in flight, and the sender deletes its own partial.
    expect(discard).toHaveBeenCalledTimes(1);
    expect(discard.mock.calls[0][0]).toMatchObject({ name: 'a' });
    expect(calls[1].aborted).toBe(true);
  });

  it('never frees anything for an item that never started', () => {
    const discard = vi.fn();
    const { send } = manualSender();
    const q = new UploadQueue({ send, limit: 1, discard });
    q.add(pick('a', 'b'), '/d/');
    q.cancel(q.items[1].id);
    expect(discard).not.toHaveBeenCalled();
  });

  it('Skip drops the file', async () => {
    const { q, send } = await conflicted();
    q.resolve(q.items[0].id, 'skip');
    expect(q.items[0].status).toBe('skipped');
    expect(send).toHaveBeenCalledTimes(1);
    expect(q.busy).toBe(false);
  });

  it('Keep both resends once with onConflict=rename and shows the name the server picked', async () => {
    const { q, calls } = await conflicted();
    q.resolve(q.items[0].id, 'keep');
    expect(calls[1].req).toMatchObject({ name: 'photo.jpg', onConflict: 'rename' });
    calls[1].reply(200, { name: 'photo (1).jpg', path: '/d/photo (1).jpg' });
    await tick();
    expect(q.items[0].status).toBe('done');
    expect(q.items[0].name).toBe('photo (1).jpg');
    expect(q.items[0].original).toBe('photo.jpg');
    expect(calls).toHaveLength(2);
  });

  it('Keep both keeps the folders of a nested name', async () => {
    const { q, calls } = await conflicted(['trip/IMG.HEIC']);
    q.resolve(q.items[0].id, 'keep');
    expect(calls[1].req).toMatchObject({ name: 'trip/IMG.HEIC', onConflict: 'rename' });
    calls[1].reply(200, { name: 'IMG (1).HEIC', path: '/d/trip/IMG (1).HEIC' });
    await tick();
    expect(q.items[0].name).toBe('trip/IMG (1).HEIC');
    expect(q.items[0].original).toBe('trip/IMG.HEIC');
  });

  it('Keep both leaves the name alone when the reply is not JSON', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('photo.jpg'), '/d/');
    calls[0].reply(409, { error: 'conflict', message: 'exists' });
    await tick();
    q.resolve(q.items[0].id, 'keep');
    calls[1].reply(200, 'ok');
    await tick();
    expect(q.items[0].status).toBe('done');
    expect(q.items[0].name).toBe('photo.jpg');
  });

  it('a 409 after Keep both fails with the server message and sends nothing more', async () => {
    const onError = vi.fn();
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send, onError });
    q.add(pick('photo.jpg'), '/d/');
    calls[0].reply(409, { error: 'conflict', message: 'exists' });
    await tick();
    q.resolve(q.items[0].id, 'keep');
    calls[1].reply(409, { error: 'conflict', message: 'too many copies of that name' });
    await tick();
    await tick();
    expect(q.items[0].status).toBe('failed');
    expect(q.items[0].error).toBe('too many copies of that name');
    expect(q.conflict).toBeUndefined();
    expect(send).toHaveBeenCalledTimes(2);
    expect(onError).toHaveBeenCalledWith(q.items[0]);
  });

  it('an answer for all applies to the open conflicts and later ones', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('a', 'b', 'c', 'd'), '/');
    calls[0].reply(409);
    calls[1].reply(409);
    await tick();
    q.resolve(q.items[0].id, 'skip', true);
    expect(statuses(q).slice(0, 2)).toEqual(['skipped', 'skipped']);
    calls[2].reply(409);
    await tick();
    expect(q.items[2].status).toBe('skipped');
  });

  it('Keep both for all resends each conflict with onConflict=rename', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('a', 'b', 'c'), '/');
    calls[0].reply(409);
    calls[1].reply(409);
    await tick();
    q.resolve(q.items[0].id, 'keep', true);
    expect(calls[3].req).toMatchObject({ name: 'a', onConflict: 'rename' });
    expect(calls[4].req).toMatchObject({ name: 'b', onConflict: 'rename' });
    calls[2].reply(409);
    await tick();
    expect(calls[5].req).toMatchObject({ name: 'c', onConflict: 'rename' });
  });

  for (const all of [false, true]) {
    it(`a 409 after Overwrite fails with the server message (all=${all})`, async () => {
      const onError = vi.fn();
      const { send, calls } = manualSender();
      const q = new UploadQueue({ send, onError });
      q.add(pick('a'), '/d/');
      calls[0].reply(409, { error: 'conflict', message: 'already exists' });
      await tick();
      q.resolve(q.items[0].id, 'overwrite', all);
      expect(calls[1].req.onConflict).toBe('overwrite');
      calls[1].reply(409, { error: 'conflict', message: 'a folder has that name' });
      await tick();
      await tick();
      expect(q.items[0].status).toBe('failed');
      expect(q.items[0].error).toBe('a folder has that name');
      expect(q.conflict).toBeUndefined();
      expect(q.busy).toBe(false);
      expect(send).toHaveBeenCalledTimes(2);
      expect(onError).toHaveBeenCalledWith(q.items[0]);
    });
  }
});

describe('UploadQueue with a chosen conflict policy', () => {
  it('sends the first request with the policy it was added with', () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('image.jpg'), '/d/', false, 'rename');
    expect(calls[0].req).toMatchObject({ dir: '/d/', name: 'image.jpg', onConflict: 'rename' });
    expect(q.items[0].onConflict).toBe('rename');
  });

  it('defaults to onConflict=fail', () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('image.jpg'), '/d/');
    expect(calls[0].req.onConflict).toBe('fail');
  });

  it('shows the name the server picked, keeping the folders of the original', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('image.jpg', 'trip/IMG.HEIC'), '/d/', false, 'rename');
    calls[0].reply(200, { name: 'image (1).jpg', path: '/d/image (1).jpg' });
    calls[1].reply(200, { name: 'IMG (1).HEIC', path: '/d/trip/IMG (1).HEIC' });
    await tick();
    expect(q.items.map((i) => i.status)).toEqual(['done', 'done']);
    expect(q.items.map((i) => i.name)).toEqual(['image (1).jpg', 'trip/IMG (1).HEIC']);
    expect(q.items.map((i) => i.original)).toEqual(['image.jpg', 'trip/IMG.HEIC']);
  });

  it('a 409 fails with the server message and never asks', async () => {
    const onError = vi.fn();
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send, onError });
    q.add(pick('image.jpg'), '/d/', false, 'rename');
    calls[0].reply(409, { error: 'conflict', message: 'too many copies of that name' });
    await tick();
    await tick();
    expect(q.items[0].status).toBe('failed');
    expect(q.items[0].error).toBe('too many copies of that name');
    expect(q.conflict).toBeUndefined();
    expect(q.busy).toBe(false);
    expect(send).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledWith(q.items[0]);
  });
});

describe('413', () => {
  it('names the max upload size from info', async () => {
    const { send, calls } = manualSender();
    const onError = vi.fn();
    const q = new UploadQueue({ send, onError, maxUpload: () => 10 * 1024 * 1024 });
    q.add(pick('big.iso'), '/');
    calls[0].reply(413, { error: 'too_large', message: 'too large' });
    await tick();
    expect(q.items[0].status).toBe('failed');
    expect(q.items[0].error).toBe('Too large. The upload limit is 10 MB.');
    expect(onError).toHaveBeenCalledOnce();
  });

  it('tooLargeMessage without a limit', () => {
    expect(tooLargeMessage(null)).toBe('Too large for this server.');
  });
});

describe('xhrSend', () => {
  afterEach(() => vi.unstubAllGlobals());

  class FakeXhr {
    static last: FakeXhr;
    method = '';
    url = '';
    headers: Record<string, string> = {};
    body: unknown;
    status = 0;
    responseText = '';
    upload: { onprogress: ((e: { loaded: number }) => void) | null } = { onprogress: null };
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onabort: (() => void) | null = null;
    constructor() {
      FakeXhr.last = this;
    }
    open(m: string, u: string) {
      this.method = m;
      this.url = u;
    }
    setRequestHeader(k: string, v: string) {
      this.headers[k] = v;
    }
    send(b: unknown) {
      this.body = b;
    }
    abort() {
      this.onabort?.();
    }
  }

  it('PUTs the body with the write header, the encoded URL and progress', async () => {
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const file = new File(['abc'], 'x');
    const progress = vi.fn();
    const t = xhrSend({ dir: '/a b/', name: 'trip/c d.txt', onConflict: 'overwrite', file }, progress);
    const x = FakeXhr.last;
    expect(x.method).toBe('PUT');
    expect(x.url).toBe('/__serv/api/fs/upload?path=/a%20b/&name=trip%2Fc%20d.txt&onConflict=overwrite');
    expect(x.headers['X-Serv-Write']).toBe('1');
    expect(x.body).toBe(file);
    x.upload.onprogress?.({ loaded: 2 });
    expect(progress).toHaveBeenCalledWith(2);
    x.status = 200;
    x.responseText = '{"name":"c d.txt"}';
    x.onload?.();
    expect(await t.done).toEqual({ status: 200, body: '{"name":"c d.txt"}' });
  });

  it('reports an abort as -1', async () => {
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const t = xhrSend({ dir: '/', name: 'x', onConflict: 'fail', file: new Blob() }, () => {});
    t.abort();
    expect((await t.done).status).toBe(-1);
    expect(uploadUrl('/', 'x', 'fail')).toBe('/__serv/api/fs/upload?path=/&name=x');
    expect(uploadUrl('/', 'x', 'rename')).toBe('/__serv/api/fs/upload?path=/&name=x&onConflict=rename');
  });

  it('builds the URL under a path prefix with a root-relative path=', () => {
    setPrefixForTest('/files');
    try {
      expect(uploadUrl('/a b/', 'x', 'overwrite')).toBe(
        '/files/__serv/api/fs/upload?path=/a%20b/&name=x&onConflict=overwrite',
      );
    } finally {
      setPrefixForTest(null);
    }
  });
});

describe('UploadQueue resumable requests', () => {
  it('gives each item its own token and sends resume only after the first start', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('a.txt', 'b.txt'), '/');
    const [a, b] = q.items;
    expect(a.token).toMatch(/^[A-Za-z0-9._-]{16,64}$/);
    expect(b.token).not.toBe(a.token);
    expect(calls[0].req.token).toBe(a.token);
    expect(calls[0].req.resume).toBe(false);
    calls[0].reply(0);
    await tick();
    expect(a.attempts).toBe(1);
    q.retry(a.id);
    expect(calls[2].req.token).toBe(a.token);
    expect(calls[2].req.resume).toBe(true);
    expect(a.attempts).toBe(2);
  });

  it('keeps the token across a conflict answer', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('a.txt'), '/');
    const token = q.items[0].token;
    calls[0].reply(409);
    await tick();
    q.resolve(q.items[0].id, 'overwrite');
    expect(calls[1].req).toMatchObject({ token, resume: true, onConflict: 'overwrite' });
  });

  it('uses cryptographic randomness without crypto.randomUUID', () => {
    const getRandomValues = vi.fn(globalThis.crypto.getRandomValues.bind(globalThis.crypto));
    vi.stubGlobal('crypto', { getRandomValues });
    try {
      const q = new UploadQueue({ send: manualSender().send });
      q.add(pick('a.txt'), '/');
      expect(q.items[0].token).toMatch(/^[A-Za-z0-9._-]{16,64}$/);
      expect(getRandomValues).toHaveBeenCalledOnce();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('follows the sender onState into item.resuming', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('a.txt'), '/');
    calls[0].state(true);
    expect(q.items[0].resuming).toBe(true);
    calls[0].state(false);
    expect(q.items[0].resuming).toBe(false);
  });

  it('clears resuming on finish, cancel and cancel all', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('a.txt', 'b.txt', 'c.txt'), '/');
    calls.forEach((c) => c.state(true));
    expect(q.items.every((i) => i.resuming)).toBe(true);
    calls[0].reply(200, { name: 'a.txt' });
    await tick();
    expect(q.items[0].resuming).toBe(false);
    q.cancel(q.items[1].id);
    expect(q.items[1].resuming).toBe(false);
    q.cancelAll();
    expect(q.items[2].resuming).toBe(false);
    // A late state report from a canceled transfer changes nothing.
    calls[2].state(true);
    expect(q.items[2].resuming).toBe(false);
  });

  it('starts a retry with resuming off', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('a.txt'), '/');
    calls[0].state(true);
    calls[0].reply(500);
    await tick();
    q.retry(q.items[0].id);
    expect(q.items[0].resuming).toBe(false);
  });
});
