import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry, Op } from '../api/types';
import { setPrefixForTest } from '../app/prefix';
import { openSave } from '../save';
import { browserActions } from './actions';
import type { BatchContext } from './batch';
import { entry, stubSaveSupport } from './testutil';

vi.mock('../save', async (orig) => ({ ...(await orig<typeof import('../save')>()), openSave: vi.fn() }));

const D = '/d/';
const photo = entry(D, 'b c.jpg', 'image', { size: 30, mtime: 2 });
const clip = entry(D, 'a.mp4', 'video', { size: 40, mtime: 3 });
const note = entry(D, 'n.txt', 'text', { size: 5 });
const folder = entry(D, 'sub', 'directory');
const mkv = entry(D, 'm.mkv', 'video', { size: 50 });

let clicked: string[];

beforeEach(() => {
  setPrefixForTest('');
  vi.mocked(openSave).mockReset();
  clicked = [];
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
    clicked.push(this.getAttribute('href')!);
  });
});
afterEach(() => {
  setPrefixForTest(null);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const ctx = (entries: Entry[], can: Op[] = ['read']): BatchContext => ({ dir: D, entries, can });
const ids = (c: BatchContext) => browserActions(c).map((a) => a.id);
const action = (c: BatchContext, id: string) => browserActions(c).find((a) => a.id === id)!;

describe('which actions a selection has', () => {
  it('has no Save to Photos where the browser cannot share files', () => {
    expect(ids(ctx([photo, clip]))).toEqual(['download', 'copy-command']);
  });

  it('has Save to Photos after Download when one entry can be saved', () => {
    stubSaveSupport();
    const c = ctx([folder, note, photo]);
    expect(ids(c)).toEqual(['download', 'save-photos', 'copy-command']);
    const save = action(c, 'save-photos');
    expect(save).toMatchObject({ label: 'Save to Photos', icon: 'savephoto' });
    expect(save.choices).toBeUndefined();
  });

  it('has none when no entry can be saved', () => {
    stubSaveSupport();
    expect(ids(ctx([folder, note, mkv]))).toEqual(['download', 'copy-command']);
  });

  it('has nothing without read', () => {
    stubSaveSupport();
    expect(ids(ctx([photo, clip], ['upload']))).toEqual([]);
  });
});

describe('saving a selection', () => {
  it('opens the dialog on the files that can be saved, in selection order', () => {
    stubSaveSupport();
    const c = ctx([folder, photo, note, clip, mkv]);
    action(c, 'save-photos').run(c);
    expect(openSave).toHaveBeenCalledExactlyOnceWith({
      items: [
        { name: 'b c.jpg', url: '/d/b%20c.jpg', size: 30, mtime: 2 },
        { name: 'a.mp4', url: '/d/a.mp4', size: 40, mtime: 3 },
      ],
      skipped: 3,
      download: expect.any(Function),
    });
    expect(clicked).toEqual([]);
  });

  it('falls back to downloading the whole selection, as Download does', () => {
    stubSaveSupport();
    const c = ctx([folder, photo, note]);
    action(c, 'download').run(c);
    action(c, 'save-photos').run(c);
    vi.mocked(openSave).mock.calls[0][0].download();
    expect(clicked).toHaveLength(2);
    expect(clicked[1]).toBe(clicked[0]);
    expect(clicked[1]).toBe('/__serv/download?path=/d/&name=sub&name=b%20c.jpg&name=n.txt');
  });
});
