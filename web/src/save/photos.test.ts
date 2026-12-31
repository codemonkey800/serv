import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { isAbort } from '../api/error';
import type { Entry } from '../api/types';
import {
  canSave,
  loadFile,
  MAX_SAVE_BYTES,
  MAX_SAVE_FILES,
  overLimit,
  pickSavable,
  resetSaveSupport,
  SaveError,
  saveSupported,
  saveType,
  shareFiles,
  type SaveItem,
} from './photos';

const share = vi.fn<(data?: ShareData) => Promise<void>>();
const canShare = vi.fn<(data?: ShareData) => boolean>();

const onNavigator = (key: 'share' | 'canShare', value: unknown) =>
  Object.defineProperty(navigator, key, { configurable: true, value });

/** A phone on HTTPS whose browser shares files, which jsdom is none of. */
function stubSupport({ secure = true, pointer = 'coarse' } = {}) {
  vi.stubGlobal('isSecureContext', secure);
  vi.stubGlobal('matchMedia', (q: string) => ({ matches: q === `(pointer: ${pointer})` }));
  onNavigator('share', share);
  onNavigator('canShare', canShare);
}

beforeEach(() => {
  share.mockReset().mockResolvedValue(undefined);
  canShare.mockReset().mockReturnValue(true);
  resetSaveSupport();
});

afterEach(() => {
  Reflect.deleteProperty(navigator, 'share');
  Reflect.deleteProperty(navigator, 'canShare');
  Reflect.deleteProperty(navigator, 'userAgentData');
  vi.unstubAllGlobals();
});

/** What only Chromium has. */
const stubChromium = () => Object.defineProperty(navigator, 'userAgentData', { configurable: true, value: {} });

const entry = (name: string, over: Partial<Entry> = {}): Entry => ({
  name,
  path: '/' + name,
  kind: 'other',
  mime: 'application/octet-stream',
  size: 1,
  mtime: 0,
  isDir: false,
  isSymlink: false,
  hidden: false,
  ...over,
});

describe('saveType', () => {
  it.each([
    ['a.jpg', 'image/jpeg'],
    ['a.jpeg', 'image/jpeg'],
    ['a.png', 'image/png'],
    ['a.gif', 'image/gif'],
    ['a.webp', 'image/webp'],
    ['a.heic', 'image/heic'],
    ['a.heif', 'image/heif'],
    ['a.mp4', 'video/mp4'],
    ['a.mov', 'video/quicktime'],
    ['IMG.JPG', 'image/jpeg'],
    ['a.MOV', 'video/quicktime'],
  ])('gives %s the type %s', (name, type) => {
    expect(saveType(name)).toBe(type);
  });

  it.each(['a.mkv', 'a.webm', 'a.avi', 'a.svg', 'a.txt', 'jpg', 'a.constructor'])('has none for %s', (name) => {
    expect(saveType(name)).toBeNull();
  });
});

describe('saveSupported', () => {
  it('is false in a browser without any of it', () => {
    expect(saveSupported()).toBe(false);
  });

  it('is true on a touch device with file sharing on a secure page', () => {
    stubSupport();
    expect(saveSupported()).toBe(true);
  });

  it.each(['share', 'canShare'] as const)('is false without %s', (key) => {
    stubSupport();
    onNavigator(key, undefined);
    expect(saveSupported()).toBe(false);
  });

  it('is false in an insecure context', () => {
    stubSupport({ secure: false });
    expect(saveSupported()).toBe(false);
  });

  it('is false with a fine pointer', () => {
    stubSupport({ pointer: 'fine' });
    expect(saveSupported()).toBe(false);
  });

  it('is false on Chromium, whose share() refuses what canShare() accepts', () => {
    stubSupport();
    stubChromium();
    expect(saveSupported()).toBe(false);
  });

  it('is false when asking throws', () => {
    stubSupport();
    vi.stubGlobal('matchMedia', () => {
      throw new Error('no');
    });
    expect(saveSupported()).toBe(false);
  });
});

describe('canSave', () => {
  it('is false without support', () => {
    expect(canSave('a.jpg')).toBe(false);
  });

  it('is false for a type that cannot be saved, without asking', () => {
    stubSupport();
    expect(canSave('a.mkv')).toBe(false);
    expect(canShare).not.toHaveBeenCalled();
  });

  it('is false on Chromium, without asking', () => {
    stubSupport();
    stubChromium();
    expect(canSave('a.jpg')).toBe(false);
    expect(canShare).not.toHaveBeenCalled();
  });

  it('probes with a file of the type', () => {
    stubSupport();
    expect(canSave('Clip.MOV')).toBe(true);
    const probe = canShare.mock.calls[0][0]!.files![0];
    expect(probe.name).toBe('probe.mov');
    expect(probe.type).toBe('video/quicktime');
  });

  it('is false for only the types the browser refuses', () => {
    stubSupport();
    canShare.mockImplementation((d) => d!.files![0].type !== 'image/heic');
    expect(canSave('a.heic')).toBe(false);
    expect(canSave('a.jpg')).toBe(true);
  });

  it('probes once per extension until reset', () => {
    stubSupport();
    canSave('a.jpg');
    canSave('b.JPG');
    canSave('c.png');
    expect(canShare).toHaveBeenCalledTimes(2);
    resetSaveSupport();
    canSave('a.jpg');
    expect(canShare).toHaveBeenCalledTimes(3);
  });

  it('is false when the probe throws', () => {
    stubSupport();
    canShare.mockImplementation(() => {
      throw new TypeError('no files');
    });
    expect(canSave('a.jpg')).toBe(false);
  });
});

describe('pickSavable', () => {
  it('keeps the files that can be saved, in order, and counts the rest', () => {
    stubSupport();
    const got = pickSavable([
      entry('b.mp4'),
      entry('album.jpg', { isDir: true }),
      entry('notes.txt'),
      entry('a.png'),
    ]);
    expect(got.entries.map((e) => e.name)).toEqual(['b.mp4', 'a.png']);
    expect(got.skipped).toBe(2);
  });

  it('keeps nothing without support', () => {
    expect(pickSavable([entry('a.png')])).toEqual({ entries: [], skipped: 1 });
  });
});

describe('overLimit', () => {
  const items = (...sizes: number[]): SaveItem[] => sizes.map((size, i) => ({ name: `${i}.jpg`, url: '/', size }));

  it('allows exactly both limits', () => {
    const sizes = Array<number>(MAX_SAVE_FILES).fill(0);
    sizes[0] = MAX_SAVE_BYTES;
    expect(overLimit(items(...sizes))).toBe(false);
  });

  it('refuses one file too many', () => {
    expect(overLimit(items(...Array<number>(MAX_SAVE_FILES + 1).fill(0)))).toBe(true);
  });

  it('refuses one byte too many, summed over the files', () => {
    expect(overLimit(items(MAX_SAVE_BYTES, 1))).toBe(true);
  });
});

class FakeXhr {
  static all: FakeXhr[] = [];
  method = '';
  url = '';
  responseType = '';
  status = 0;
  response: Blob | null = null;
  sent = false;
  onprogress: ((e: { lengthComputable: boolean; loaded: number; total: number }) => void) | null = null;
  onload: (() => void) | null = null;
  onerror: (() => void) | null = null;
  abort = vi.fn();
  constructor() {
    FakeXhr.all.push(this);
  }
  open(method: string, url: string) {
    this.method = method;
    this.url = url;
  }
  send() {
    this.sent = true;
  }
  progress(loaded: number, total?: number) {
    this.onprogress?.({ lengthComputable: total !== undefined, loaded, total: total ?? 0 });
  }
  reply(status: number, body: Blob | null = new Blob(['abc'], { type: 'image/jpeg' })) {
    this.status = status;
    this.response = body;
    this.onload?.();
  }
}

describe('loadFile', () => {
  const item: SaveItem = { name: 'a.mov', url: '/a%20b/a.mov', size: 80, mtime: 1_764_547_200_000 };
  let ctl: AbortController;
  const onProgress = vi.fn();

  beforeEach(() => {
    FakeXhr.all = [];
    ctl = new AbortController();
    onProgress.mockReset();
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
  });

  const start = (over: Partial<SaveItem> = {}, maxBytes = 100) => {
    const done = loadFile({ ...item, ...over }, { signal: ctl.signal, maxBytes, onProgress });
    return { done, xhr: FakeXhr.all[FakeXhr.all.length - 1] };
  };
  const failure = (done: Promise<File>) =>
    done.then(
      () => expect.fail('expected a rejection'),
      (e: unknown) => e as SaveError,
    );

  it('gets the URL as a blob', () => {
    const { xhr } = start();
    expect(xhr.method).toBe('GET');
    expect(xhr.url).toBe('/a%20b/a.mov');
    expect(xhr.responseType).toBe('blob');
    expect(xhr.sent).toBe(true);
  });

  it('reports progress against the computable total', () => {
    const { xhr } = start();
    xhr.progress(10, 90);
    expect(onProgress).toHaveBeenLastCalledWith(10, 90);
  });

  it("falls back to the item's size, 0 when that is unknown", () => {
    start().xhr.progress(10);
    expect(onProgress).toHaveBeenLastCalledWith(10, 80);
    start({ size: 0 }).xhr.progress(20);
    expect(onProgress).toHaveBeenLastCalledWith(20, 0);
  });

  it("resolves a file with the item's name and date and the table's type", async () => {
    const { done, xhr } = start();
    xhr.reply(200, new Blob(['abc'], { type: 'application/octet-stream' }));
    const file = await done;
    expect(file.name).toBe('a.mov');
    expect(file.type).toBe('video/quicktime');
    expect(file.size).toBe(3);
    expect(file.lastModified).toBe(item.mtime);
  });

  it.each([401, 404])('rejects a %i with the status', async (status) => {
    const { done, xhr } = start();
    xhr.reply(status);
    const e = await failure(done);
    expect(e).toBeInstanceOf(SaveError);
    expect(e).toMatchObject({ reason: 'http', status });
  });

  it('rejects a network error', async () => {
    const { done, xhr } = start();
    xhr.onerror?.();
    expect(await failure(done)).toMatchObject({ reason: 'network', status: 0 });
  });

  it('rejects a 200 with no body to hold', async () => {
    const { done, xhr } = start();
    xhr.reply(200, null);
    expect(await failure(done)).toMatchObject({ reason: 'network', status: 200 });
  });

  it.each([
    ['total', 10, 101],
    ['loaded bytes', 101, undefined],
  ])('drops the request when the %s pass the budget', async (_, loaded, total) => {
    const { done, xhr } = start({ size: 0 });
    xhr.progress(loaded, total);
    expect(await failure(done)).toMatchObject({ reason: 'too-large' });
    expect(xhr.abort).toHaveBeenCalledOnce();
    expect(onProgress).not.toHaveBeenCalled();
  });

  it('rejects a blob over the budget', async () => {
    const { done, xhr } = start({}, 2);
    xhr.reply(200);
    expect(await failure(done)).toMatchObject({ reason: 'too-large' });
  });

  it('rejects a page in place of the file', async () => {
    const { done, xhr } = start();
    xhr.reply(200, new Blob(['<p>Sign in</p>'], { type: 'text/html; charset=utf-8' }));
    expect(await failure(done)).toMatchObject({ reason: 'not-media', status: 200 });
  });

  it('cancels the request when the signal aborts', async () => {
    const { done, xhr } = start();
    ctl.abort();
    expect(isAbort(await failure(done))).toBe(true);
    expect(xhr.abort).toHaveBeenCalledOnce();
    xhr.progress(10, 90);
    expect(onProgress).not.toHaveBeenCalled();
  });

  it('leaves a finished request alone when the signal aborts later', async () => {
    const { done, xhr } = start();
    xhr.reply(200);
    await done;
    ctl.abort();
    expect(xhr.abort).not.toHaveBeenCalled();
  });

  it('sends nothing for a signal that already aborted', async () => {
    ctl.abort();
    const { done } = start();
    expect(isAbort(await failure(done))).toBe(true);
    expect(FakeXhr.all).toHaveLength(0);
  });
});

describe('shareFiles', () => {
  const files = [new File(['a'], 'a.jpg', { type: 'image/jpeg' })];

  beforeEach(() => stubSupport());

  it('has called share with only the files by the time it returns', async () => {
    const done = shareFiles(files);
    expect(share).toHaveBeenCalledExactlyOnceWith({ files });
    expect(await done).toBe('shared');
  });

  it.each([
    ['AbortError', 'dismissed'],
    ['NotAllowedError', 'blocked'],
    ['DataError', 'failed'],
    ['InvalidStateError', 'failed'],
  ])('answers a %s with %s', async (name, outcome) => {
    share.mockRejectedValue(new DOMException('no', name));
    expect(await shareFiles(files)).toBe(outcome);
  });

  it('fails on any other rejection', async () => {
    share.mockRejectedValue(new TypeError('no files'));
    expect(await shareFiles(files)).toBe('failed');
  });

  it('fails without sharing when the files cannot be shared', async () => {
    canShare.mockReturnValue(false);
    expect(await shareFiles(files)).toBe('failed');
    expect(share).not.toHaveBeenCalled();
  });

  it('fails when share throws', async () => {
    share.mockImplementation(() => {
      throw new TypeError('no');
    });
    expect(await shareFiles(files)).toBe('failed');
  });
});
