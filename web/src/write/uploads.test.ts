import { afterEach, describe, expect, it, vi } from 'vitest';
import { setPrefixForTest } from '../app/prefix';
import type { PickedFile } from './drop';
import { statusText } from './Queue';
import { resumableSender, type PatchArgs, type Wire, type WireResult } from './resumable';
import { localUploadStore, STORE_PREFIX, uploadKey, type UploadStore } from './upload-store';
import {
  tooLargeMessage,
  TOUCH_MS,
  UploadQueue,
  uploadUrl,
  xhrSend,
  type QueueOptions,
  type SendRequest,
  type Transfer,
} from './uploads';

/** A sender whose requests the test answers by hand. */
function manualSender() {
  const calls: {
    req: SendRequest;
    progress: (n: number) => void;
    state: (resuming: boolean) => void;
    resumed: (held: number) => void;
    reply: (status: number, body?: unknown) => void;
    aborted: boolean;
  }[] = [];
  const send = vi.fn((
    req: SendRequest,
    progress: (n: number) => void,
    state = (_r: boolean) => {},
    resumed = (_held: number) => {},
  ): Transfer => {
    let ok!: (r: { status: number; body: string }) => void;
    const done = new Promise<{ status: number; body: string }>((r) => (ok = r));
    const call = {
      req,
      progress,
      state,
      resumed,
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

  it('names the folder when the server refuses to replace the file', async () => {
    const { send, calls } = manualSender();
    const q = new UploadQueue({ send });
    q.add(pick('trip/a.txt'), '/d/', true);
    calls[0].reply(409, { error: 'conflict', message: 'the file already exists' });
    await tick();
    q.resolve(q.items[0].id, 'overwrite');
    calls[1].reply(409, { error: 'conflict', message: 'the file already exists' });
    await tick();
    expect(q.items[0].status).toBe('failed');
    expect(q.items[0].error).toBe("the file already exists, and replacing it isn't allowed in /d/trip/");
  });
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

describe('UploadQueue with pieces', () => {
  const content = '0123456789';
  const files = (...names: string[]): PickedFile[] => names.map((n) => ({ file: new File([content], n), name: n }));

  /**
   * A wire that behaves like the server: it holds bytes per token, refuses any other offset and
   * answers a PATCH only when the test releases it.
   */
  function pieceServer() {
    const held = new Map<string, number>();
    const log: string[] = [];
    const patches: PatchArgs[] = [];
    const scripted = new Map<string, WireResult>();
    const pending: { name: string; token: string; release: () => void }[] = [];
    const peak = { total: 0, perToken: 0 };
    let onBytes = () => {};
    const answer = (status: number, offset: number | null, body = ''): WireResult => ({ status, offset, body });

    const wire: Wire = {
      patch(a, onSent) {
        const key = `${a.name}@${a.offset}`;
        log.push(`PATCH ${key}`);
        patches.push(a);
        let ok!: (r: WireResult) => void;
        const done = new Promise<WireResult>((r) => (ok = r));
        const entry = {
          name: a.name,
          token: a.token,
          release: () => {
            pending.splice(pending.indexOf(entry), 1);
            for (const sent of [Math.floor(a.body.size / 2), a.body.size]) {
              onSent(sent);
              onBytes();
            }
            const script = scripted.get(key);
            if (script) {
              scripted.delete(key);
              return ok(script);
            }
            const have = held.get(a.token) ?? 0;
            if (a.offset !== have) return ok(answer(409, have));
            const next = have + a.body.size;
            held.set(a.token, next);
            if (next < a.length) return ok(answer(204, next));
            ok(answer(200, next, JSON.stringify({ name: a.name, path: `${a.dir}${a.name}` })));
          },
        };
        pending.push(entry);
        peak.total = Math.max(peak.total, pending.length);
        peak.perToken = Math.max(peak.perToken, pending.filter((p) => p.token === a.token).length);
        return {
          abort: () => {
            const i = pending.indexOf(entry);
            if (i >= 0) pending.splice(i, 1);
            ok(answer(-1, null));
          },
          done,
        };
      },
      head(a) {
        log.push(`HEAD ${a.name}`);
        return { abort: () => {}, done: Promise.resolve(answer(204, held.get(a.token) ?? 0)) };
      },
      async del(a) {
        log.push(`DELETE ${a.name}`);
        held.delete(a.token);
      },
    };

    /** Answers the PATCH in flight for `name`, then lets the sender and the queue react. */
    const release = async (name: string) => {
      const p = pending.find((x) => x.name === name);
      if (!p) throw new Error(`no PATCH in flight for ${name}`);
      p.release();
      await tick();
    };

    return {
      wire,
      log,
      patches,
      pending,
      peak,
      release,
      /** Answers the request at `name@offset` with this instead, once. */
      script: (key: string, status: number, body = '') => scripted.set(key, answer(status, null, body)),
      watch: (f: () => void) => (onBytes = f),
    };
  }

  function setup() {
    const server = pieceServer();
    const send = resumableSender({ wire: server.wire, sleep: () => Promise.resolve(), pieceSize: 4 });
    return { server, q: new UploadQueue({ send }) };
  }

  it('uploads a file piece by piece and ends at its size', async () => {
    const { server, q } = setup();
    const [item] = q.add(files('a'), '/d/');
    await server.release('a');
    expect(item.loaded).toBe(4);
    await server.release('a');
    expect(item.loaded).toBe(8);
    await server.release('a');
    expect(item.loaded).toBe(10);
    expect(item.status).toBe('done');
    expect(item.entry).toEqual({ name: 'a', path: '/d/a' });
    expect(server.log).toEqual(['PATCH a@0', 'PATCH a@4', 'PATCH a@8']);
  });

  it('loaded never drops at a piece boundary and the row never shows resuming', async () => {
    const { server, q } = setup();
    const [item] = q.add(files('a'), '/d/');
    const loaded: number[] = [];
    const resuming: boolean[] = [];
    const sample = () => {
      loaded.push(item.loaded);
      resuming.push(item.resuming);
    };
    server.watch(sample);
    for (let i = 0; i < 3; i++) {
      await server.release('a');
      sample();
    }
    expect(item.status).toBe('done');
    expect(loaded).toEqual([...loaded].sort((x, y) => x - y));
    expect(loaded.at(-1)).toBe(10);
    expect(resuming).not.toContain(true);
  });

  it('keeps one PATCH in flight per file while three files upload side by side', async () => {
    const { server, q } = setup();
    q.add(files('a', 'b', 'c', 'd'), '/d/');
    expect(server.pending.map((p) => p.name)).toEqual(['a', 'b', 'c']);
    for (const name of ['b', 'a', 'c', 'c']) await server.release(name);
    expect(statuses(q)).toEqual(['uploading', 'uploading', 'uploading', 'waiting']);
    await server.release('c');
    expect(statuses(q)).toEqual(['uploading', 'uploading', 'done', 'uploading']);
    for (const name of ['a', 'd', 'b', 'a', 'd', 'b', 'd']) await server.release(name);
    expect(statuses(q).every((s) => s === 'done')).toBe(true);
    expect(server.peak).toEqual({ total: 3, perToken: 1 });
    for (const name of ['a', 'b', 'c', 'd']) {
      expect(server.patches.filter((p) => p.name === name).map((p) => p.offset)).toEqual([0, 4, 8]);
    }
  });

  it('adds the pieces of every file into the total progress', async () => {
    const { server, q } = setup();
    q.add(files('a', 'b'), '/d/');
    for (const name of ['a', 'b', 'a']) await server.release(name);
    expect(q.items.map((i) => i.loaded)).toEqual([8, 4]);
    expect(q.stats().loaded).toBe(12);
    for (const name of ['a', 'b', 'b']) await server.release(name);
    expect(q.stats().loaded).toBe(20);
    expect(q.stats().bytes).toBe(20);
  });

  it('cancel in the middle of a file sends DELETE and no further piece', async () => {
    const { server, q } = setup();
    const [item] = q.add(files('a'), '/d/');
    await server.release('a');
    q.cancel(item.id);
    await tick();
    expect(item.status).toBe('canceled');
    expect(server.log).toEqual(['PATCH a@0', 'PATCH a@4', 'DELETE a']);
    expect(server.pending).toHaveLength(0);
  });

  it("Retry after a failure in the middle of a file continues from the server's offset", async () => {
    const { server, q } = setup();
    server.script('a@4', 500, '{"message":"boom"}');
    const [item] = q.add(files('a'), '/d/');
    await server.release('a');
    await server.release('a');
    expect(item.status).toBe('failed');
    expect(item.error).toBe('boom');
    q.retry(item.id);
    await tick();
    await server.release('a');
    await server.release('a');
    expect(item.status).toBe('done');
    expect(server.log).toEqual(['PATCH a@0', 'PATCH a@4', 'HEAD a', 'PATCH a@4', 'PATCH a@8']);
    expect(server.patches.every((p) => p.token === item.token)).toBe(true);
  });

  it('a name conflict on a later piece asks, and Overwrite continues the same upload', async () => {
    const { server, q } = setup();
    server.script('a@4', 409, '{"message":"exists"}');
    const [item] = q.add(files('a'), '/d/');
    await server.release('a');
    await server.release('a');
    expect(item.status).toBe('conflict');
    q.resolve(item.id, 'overwrite');
    await tick();
    await server.release('a');
    await server.release('a');
    expect(item.status).toBe('done');
    expect(server.log).toEqual(['PATCH a@0', 'PATCH a@4', 'HEAD a', 'PATCH a@4', 'PATCH a@8']);
    expect(server.patches.map((p) => p.onConflict)).toEqual(['fail', 'fail', 'overwrite', 'overwrite']);
    expect(server.patches.every((p) => p.token === item.token)).toBe(true);
  });
});

describe('UploadQueue remembering uploads', () => {
  const HOUR = 60 * 60 * 1000;

  afterEach(() => {
    localStorage.clear();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const file = (name: string, text = name, lastModified = 1000): PickedFile => ({
    file: new File([text], name, { lastModified }),
    name,
  });
  const thousand = () => file('big', 'x'.repeat(1000));
  const stored = () => Object.keys(localStorage).filter((k) => k.startsWith(STORE_PREFIX));
  const entry = (name: string, size = name.length, dir = '/d/') => {
    const raw = localStorage.getItem(uploadKey({ user: null, dir, name, size, lastModified: 1000 })!);
    return raw === null ? null : (JSON.parse(raw) as { token: string; at: number });
  };

  /** A queue as a new page would build it: its own sender, the storage of the earlier ones. */
  function page(opts: QueueOptions = {}) {
    const { send, calls } = manualSender();
    const discard = vi.fn();
    const q = new UploadQueue({ send, discard, store: localUploadStore(), ...opts });
    return { q, calls, discard };
  }

  it('reuses the token after a reload and asks the server first', () => {
    const first = page();
    const [a] = first.q.add([file('a')], '/d/');
    expect(first.calls[0].req.resume).toBe(false);
    expect(a.resumed).toBe(false);

    const second = page();
    const [b] = second.q.add([file('a')], '/d/');
    expect(b.resumed).toBe(true);
    expect(second.calls[0].req).toMatchObject({ token: a.token, resume: true });
  });

  it('stores an entry when an item starts, not when it is queued', async () => {
    const { q, calls } = page({ limit: 1 });
    const [a] = q.add([file('a'), file('b')], '/d/');
    expect(entry('a')?.token).toBe(a.token);
    expect(entry('b')).toBeNull();
    calls[0].reply(200);
    await tick();
    expect(entry('b')?.token).toBe(q.items[1].token);
  });

  it('removes the entry when an upload finishes', async () => {
    const { q, calls } = page();
    q.add([file('a')], '/d/');
    calls[0].reply(200);
    await tick();
    expect(stored()).toEqual([]);
  });

  it('removes the entry on cancel, in flight or waiting', () => {
    const before = page();
    before.q.add([file('a'), file('b')], '/d/');
    const { q } = page({ limit: 1 });
    const [a, b] = q.add([file('a'), file('b')], '/d/');
    q.cancel(b.id);
    expect(entry('b')).toBeNull();
    expect(entry('a')).not.toBeNull();
    q.cancel(a.id);
    expect(stored()).toEqual([]);
  });

  it('removes the entry on Skip', async () => {
    const { q, calls } = page();
    q.add([file('a')], '/d/');
    calls[0].reply(409);
    await tick();
    expect(stored()).toHaveLength(1);
    q.resolve(q.items[0].id, 'skip');
    expect(stored()).toEqual([]);
  });

  it('cancel all removes the entries of open items', async () => {
    const { q, calls } = page();
    q.add([file('a'), file('b')], '/d/');
    calls[0].reply(409);
    await tick();
    expect(stored()).toHaveLength(2);
    q.cancelAll();
    expect(stored()).toEqual([]);
  });

  it('keeps the entry when the browser, not Cancel, ends a request', async () => {
    const { q, calls } = page();
    const [a] = q.add([file('a')], '/d/');
    calls[0].reply(-1);
    await tick();
    expect(a.status).toBe('canceled');
    expect(entry('a')?.token).toBe(a.token);
    const [again] = q.add([file('a')], '/d/');
    expect(again.token).toBe(a.token);
  });

  it('keeps the entry of a failed item, which a new queue resumes and clear removes', async () => {
    const first = page();
    const [a] = first.q.add([file('a')], '/d/');
    first.calls[0].reply(500, { message: 'boom' });
    await tick();
    expect(entry('a')?.token).toBe(a.token);

    const second = page();
    second.q.add([file('a')], '/d/');
    expect(second.calls[0].req).toMatchObject({ token: a.token, resume: true });
    second.calls[0].reply(500);
    await tick();
    second.q.clear();
    expect(stored()).toEqual([]);
  });

  it('retries with the same token and keeps the entry', async () => {
    const { q, calls } = page();
    const [a] = q.add([file('a')], '/d/');
    calls[0].reply(500);
    await tick();
    q.retry(a.id);
    expect(calls[1].req).toMatchObject({ token: a.token, resume: true });
    expect(entry('a')?.token).toBe(a.token);
  });

  for (const answer of ['overwrite', 'keep'] as const) {
    it(`keeps the entry across a conflict answered with ${answer}`, async () => {
      const { q, calls } = page();
      const [a] = q.add([file('a')], '/d/');
      calls[0].reply(409);
      await tick();
      expect(entry('a')?.token).toBe(a.token);
      q.resolve(a.id, answer);
      expect(calls[1].req).toMatchObject({ token: a.token, resume: true });
      expect(entry('a')?.token).toBe(a.token);
    });
  }

  it('discards and forgets a resumed item canceled before it starts', () => {
    const first = page();
    const [a] = first.q.add([file('a')], '/d/');
    const { q, calls, discard } = page({ limit: 1 });
    const [, resumed] = q.add([file('other'), file('a')], '/d/');
    expect(resumed.attempts).toBe(0);
    q.cancel(resumed.id);
    expect(calls).toHaveLength(1);
    expect(discard).toHaveBeenCalledWith({ dir: '/d/', name: 'a', token: a.token });
    expect(entry('a')).toBeNull();
  });

  for (const end of ['finishes', 'is canceled'] as const) {
    it(`gives a second item of one file its own upload, which leaves the entry alone when it ${end}`, async () => {
      const { q, calls } = page();
      const [a, b] = q.add([file('a'), file('a')], '/d/');
      expect(b.token).not.toBe(a.token);
      expect(b.storeKey).toBeNull();
      expect(calls[1].req.resume).toBe(false);
      if (end === 'finishes') calls[1].reply(200);
      else q.cancel(b.id);
      await tick();
      expect(entry('a')?.token).toBe(a.token);
    });
  }

  /** A row whose request the browser ended, then the same file picked again: both hold one token. */
  async function pickedAgainAfterTheBrowserStopped() {
    const p = page();
    const [a] = p.q.add([file('a')], '/d/');
    p.calls[0].reply(-1);
    await tick();
    const [b] = p.q.add([file('a')], '/d/');
    expect(b.token).toBe(a.token);
    return { ...p, a, b, shared: b.token };
  }

  it('retries a row as a new upload when another row now holds its file', async () => {
    const { q, calls, discard, a, b, shared } = await pickedAgainAfterTheBrowserStopped();
    q.retry(a.id);
    expect(a.token).not.toBe(shared);
    expect(a.storeKey).toBeNull();
    expect(a.attempts).toBe(1);
    expect(calls[2].req).toMatchObject({ token: a.token, resume: false });
    expect(b.token).toBe(shared);
    q.cancel(a.id);
    expect(discard).not.toHaveBeenCalled();
    expect(entry('a')?.token).toBe(shared);
  });

  it('holds the file from the moment of Retry, while the row still waits', async () => {
    const { q, calls } = page({ limit: 1 });
    const [a] = q.add([file('a')], '/d/');
    calls[0].reply(-1);
    await tick();
    q.add([file('other')], '/d/');
    q.retry(a.id);
    expect(a.status).toBe('waiting');
    const [b] = q.add([file('a')], '/d/');
    expect(b.token).not.toBe(a.token);
    expect(b.storeKey).toBeNull();
  });

  /** A failed row, then the same file picked again while the row is still listed. */
  async function pickedAgainAfterAFailure() {
    const p = page();
    const [old] = p.q.add([file('a')], '/d/');
    const token = old.token;
    p.calls[0].reply(500);
    await tick();
    const [next] = p.q.add([file('a')], '/d/');
    return { ...p, old, next, token };
  }

  it("moves a failed row's upload to the same file picked again", async () => {
    const { calls, old, next, token } = await pickedAgainAfterAFailure();
    expect(next).toMatchObject({ token, resumed: true });
    expect(next.storeKey).not.toBeNull();
    expect(calls[1].req).toMatchObject({ token, resume: true });
    expect(old.token).not.toBe(token);
    expect(old.storeKey).toBeNull();
    expect(entry('a')?.token).toBe(token);

    // So a reload continues the upload that got furthest.
    const after = page();
    after.q.add([file('a')], '/d/');
    expect(after.calls[0].req).toMatchObject({ token, resume: true });
  });

  it('retries the row that lost its upload from zero', async () => {
    const { q, calls, old, token } = await pickedAgainAfterAFailure();
    q.retry(old.id);
    expect(calls[2].req).toMatchObject({ token: old.token, resume: false });
    expect(old.token).not.toBe(token);
    expect(entry('a')?.token).toBe(token);
  });

  for (const action of ['cancel', 'clear'] as const) {
    it(`leaves the new row's upload alone on ${action} of the row that lost it`, async () => {
      const { q, discard, old, token } = await pickedAgainAfterAFailure();
      if (action === 'cancel') q.cancel(old.id);
      else q.clear();
      expect(discard).not.toHaveBeenCalled();
      expect(entry('a')?.token).toBe(token);
    });
  }

  it('refreshes the time of an entry four times within a short upload expiry', () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(5_000_000);
    const { q, calls } = page({ uploadExpiry: () => 40 });
    q.add([thousand()], '/d/');
    vi.setSystemTime(5_000_000 + 9_999);
    calls[0].progress(100);
    expect(entry('big', 1000)?.at).toBe(5_000_000);
    vi.setSystemTime(5_000_000 + 10_000);
    calls[0].progress(200);
    expect(entry('big', 1000)?.at).toBe(5_000_000 + 10_000);
  });

  // The saved time can be one refresh older than the server's last bytes.
  for (const [expiry, slack] of [[40, 10_000], [3600, TOUCH_MS]]) {
    it(`keeps an entry ${slack / 1000} s past an expiry of ${expiry} s, in load and prune`, () => {
      vi.useFakeTimers({ toFake: ['Date'] });
      vi.setSystemTime(10_000_000);
      const [a] = page().q.add([file('a')], '/d/');
      page().q.add([file('b')], '/d/');
      const later = () => page({ uploadExpiry: () => expiry, limit: 0 });

      vi.setSystemTime(10_000_000 + expiry * 1000 + slack - 1);
      expect(later().q.add([file('a')], '/d/')[0].token).toBe(a.token);
      expect(entry('b')).not.toBeNull();

      vi.setSystemTime(10_000_000 + expiry * 1000 + slack);
      expect(later().q.add([file('a')], '/d/')[0].token).not.toBe(a.token);
      expect(stored()).toEqual([]);
    });
  }

  it('remembers uploads in localStorage with the default sender', () => {
    class SilentXhr {
      upload = {};
      onabort?: () => void;
      open() {}
      setRequestHeader() {}
      send() {}
      abort() {
        this.onabort?.();
      }
    }
    vi.stubGlobal('XMLHttpRequest', SilentXhr);
    const q = new UploadQueue();
    const [a] = q.add([file('a')], '/d/');
    expect(entry('a')?.token).toBe(a.token);
    q.cancelAll();
  });

  it('takes another size, time, folder, name or user as another upload', () => {
    page().q.add([file('a')], '/d/');
    const others: [PickedFile, string, string | null][] = [
      [file('a', 'aa'), '/d/', null],
      [file('a', 'a', 2000), '/d/', null],
      [file('a'), '/e/', null],
      [file('b', 'a'), '/d/', null],
      [file('a'), '/d/', 'sam'],
    ];
    for (const [picked, dir, user] of others) {
      const { q, calls } = page({ user: () => user });
      const [item] = q.add([picked], dir);
      expect(item.resumed).toBe(false);
      expect(calls[0].req.resume).toBe(false);
    }
  });

  it('ignores and removes an entry older than the upload expiry, 24 h when unknown', () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(10_000_000);
    const [a] = page().q.add([file('a')], '/d/');
    page().q.add([file('b')], '/d/');

    vi.setSystemTime(10_000_000 + 24 * HOUR - 1);
    const [kept] = page().q.add([file('a')], '/d/');
    expect(kept.token).toBe(a.token);

    // The expiry and the quarter of it that the saved time may lag by.
    vi.setSystemTime(Date.now() + 75_000);
    const [late] = page({ uploadExpiry: () => 60, limit: 0 }).q.add([file('a')], '/d/');
    expect(late.resumed).toBe(false);
    expect(late.token).not.toBe(a.token);
    // The first add also pruned the other expired entry.
    expect(stored()).toEqual([]);
  });

  it('refreshes the time of an entry once TOUCH_MS has passed', () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(5_000_000);
    const { q, calls } = page();
    q.add([thousand()], '/d/');
    vi.setSystemTime(5_000_000 + TOUCH_MS - 1);
    calls[0].progress(100);
    expect(entry('big', 1000)?.at).toBe(5_000_000);
    vi.setSystemTime(5_000_000 + TOUCH_MS);
    calls[0].progress(200);
    expect(entry('big', 1000)?.at).toBe(5_000_000 + TOUCH_MS);
  });

  it('uploads as without a store when every store method throws', async () => {
    const boom = () => {
      throw new Error('boom');
    };
    const store: UploadStore = { load: boom, save: boom, remove: boom, prune: boom };
    const { q, calls } = page({ store });
    q.add([file('a'), file('b'), file('c')], '/d/');
    expect(calls[0].req.resume).toBe(false);
    calls[0].reply(200);
    calls[1].reply(500);
    q.cancel(q.items[2].id);
    await tick();
    q.clear();
    expect(q.items).toEqual([]);
  });

  it('writes nothing with a custom sender and no store', () => {
    const { send } = manualSender();
    new UploadQueue({ send }).add([file('a')], '/d/');
    expect(localStorage.length).toBe(0);
  });

  it('leaves the bytes the server already held out of the speed', () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(1_000_000);
    const { q, calls } = page();
    const [item] = q.add([thousand()], '/d/');
    calls[0].resumed(600);
    calls[0].progress(600);
    expect(item.loaded).toBe(600);
    expect(item.base).toBe(600);
    expect(q.stats(1_001_000).loaded).toBe(600);
    expect(q.stats(1_001_000).speed).toBe(0);
    calls[0].progress(800);
    expect(q.stats(1_001_000).speed).toBe(200);
  });

  it('times a resumed row by the bytes this start sent', () => {
    const row = {
      id: 1,
      name: 'big',
      kind: 'file' as Parameters<typeof statusText>[0]['kind'],
      status: 'uploading' as const,
      size: 1000,
      loaded: 600,
      base: 600,
      startedAt: 1000,
      resuming: false,
    };
    expect(statusText(row, 3000)).not.toContain('left');
    expect(statusText({ ...row, loaded: 800 }, 3000)).toContain('2 s left');
  });

  it('continues a reloaded upload from the offset the server holds', async () => {
    const answers: ((r: WireResult) => void)[] = [];
    const log: string[] = [];
    const tokens: string[] = [];
    const call = (entry: string, token: string) => {
      log.push(entry);
      tokens.push(token);
      let sent!: (r: WireResult) => void;
      const done = new Promise<WireResult>((r) => (sent = r));
      answers.push(sent);
      return { abort: () => sent({ status: -1, body: '', offset: null }), done };
    };
    let flow = (_n: number) => {};
    const wire: Wire = {
      patch: (a, onSent) => {
        flow = onSent;
        return call(`PATCH ${a.offset}`, a.token);
      },
      head: (a) => call('HEAD', a.token),
      del: async () => {},
    };
    const queue = () => new UploadQueue({ send: resumableSender({ wire, pieceSize: 4 }), store: localUploadStore() });
    const picked = () => [file('a', '0123456789')];

    const [before] = queue().add(picked(), '/d/');
    const q = queue();
    const [item] = q.add(picked(), '/d/');
    expect(item.resuming).toBe(true);
    expect(log).toEqual(['PATCH 0', 'HEAD']);
    answers[1]({ status: 204, body: '', offset: 6 });
    await tick();
    expect(log.at(-1)).toBe('PATCH 6');
    expect(item).toMatchObject({ loaded: 6, base: 6, resuming: true });
    flow(4);
    expect(item).toMatchObject({ loaded: 10, resuming: false });
    answers[2]({ status: 200, body: '{}', offset: 10 });
    await tick();
    expect(item.status).toBe('done');
    expect(tokens).toEqual([before.token, before.token, before.token]);
    expect(stored()).toEqual([]);
  });
});
