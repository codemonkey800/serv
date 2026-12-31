import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { go, press } from '../browser/testutil';
import { closeSave, openSave, SaveHost, SHOW_DELAY_MS, type SaveRequest } from '.';
import {
  loadFile,
  MAX_SAVE_BYTES,
  SaveError,
  shareFiles,
  type LoadOptions,
  type SaveItem,
  type ShareOutcome,
} from './photos';

vi.mock('./photos', async (orig) => ({
  ...(await orig<typeof import('./photos')>()),
  loadFile: vi.fn(),
  shareFiles: vi.fn(),
}));

interface Load {
  item: SaveItem;
  opts: LoadOptions;
  resolve: (f: File) => void;
  reject: (e: unknown) => void;
}
interface Share {
  files: File[];
  answer: (o: ShareOutcome) => void;
}

let loads: Load[];
let shares: Share[];
const download = vi.fn();

/** Runs timers and promises, then applies what they wrote. */
async function tick(ms = 0) {
  await vi.advanceTimersByTimeAsync(ms);
  flush();
  await vi.advanceTimersByTimeAsync(0);
  flush();
}

beforeEach(() => {
  vi.useFakeTimers();
  go('/d/');
  loads = [];
  shares = [];
  download.mockReset();
  vi.mocked(loadFile)
    .mockReset()
    .mockImplementation(
      (item, opts) => new Promise((resolve, reject) => loads.push({ item, opts, resolve, reject })),
    );
  vi.mocked(shareFiles)
    .mockReset()
    .mockImplementation((files) => new Promise((answer) => shares.push({ files, answer })));
});

afterEach(() => {
  closeSave();
  flush();
  Reflect.deleteProperty(navigator, 'userActivation');
  vi.useRealTimers();
});

const activation = (isActive: boolean) =>
  Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive } });

const MB = 1024 * 1024;
const item = (name: string, size = 10 * MB): SaveItem => ({ name, url: '/d/' + name, size });
const file = (name: string, type = 'image/jpeg') => new File(['abc'], name, { type });

async function open(items: SaveItem[] = [item('a.jpg')], over: Partial<SaveRequest> = {}) {
  const r = render(() => (
    <div class="app">
      <button>opener</button>
      <SaveHost />
    </div>
  ));
  screen.getByText('opener').focus();
  openSave({ items, download, ...over });
  await tick();
  return r;
}

/** Answers the newest load. */
async function loaded(type?: string) {
  const l = loads[loads.length - 1];
  l.resolve(file(l.item.name, type));
  await tick();
}

async function failed(e: unknown) {
  loads[loads.length - 1].reject(e);
  await tick();
}

async function answer(o: ShareOutcome) {
  shares[shares.length - 1].answer(o);
  await tick();
}

const button = (name: string) => screen.getByRole('button', { name }) as HTMLButtonElement;
const click = async (name: string) => {
  fireEvent.click(button(name));
  await tick();
};
const bar = () => screen.getByRole('progressbar', { name: 'Loading' });
const line = () => document.querySelector('.save-line')!.textContent;
const gone = () => expect(document.querySelector('.scrim')).toBeNull();
const signal = () => loads[0].opts.signal;

describe('loading', () => {
  it('shows nothing before the delay, then the progress dialog', async () => {
    await open();
    expect(document.querySelector('.scrim [data-quiet]')).not.toBeNull();
    expect(screen.queryByRole('dialog')).toBeNull();
    await tick(SHOW_DELAY_MS - 1);
    expect(screen.queryByRole('dialog')).toBeNull();
    await tick(1);
    expect(screen.getByRole('dialog', { name: 'Getting “a.jpg” ready…' })).toHaveAttribute('aria-modal', 'true');
    expect(bar()).toHaveAttribute('aria-valuemin', '0');
    expect(bar()).toHaveAttribute('aria-valuemax', String(10 * MB));
    expect(line()).toBe('0 B of 10 MB');
    expect(document.activeElement).toBe(button('Cancel'));
    expect(document.querySelector('[data-quiet]')).toBeNull();
    expect(loads.map((l) => [l.item.url, l.opts.maxBytes])).toEqual([['/d/a.jpg', MAX_SAVE_BYTES]]);
  });

  it('moves the bar and the line with progress', async () => {
    await open([item('a.mov', 120 * MB)]);
    await tick(SHOW_DELAY_MS);
    loads[0].opts.onProgress(30 * MB, 120 * MB);
    await tick();
    expect(bar()).toHaveAttribute('aria-valuenow', String(30 * MB));
    expect(bar().querySelector('i')!.style.width).toBe('25%');
    expect(line()).toBe('30 MB of 120 MB');
  });

  it('is indeterminate while the size is unknown', async () => {
    await open([item('a.mov', 0)]);
    await tick(SHOW_DELAY_MS);
    loads[0].opts.onProgress(3 * MB, 0);
    await tick();
    expect(bar()).toHaveClass('bar', 'ind');
    expect(bar()).not.toHaveAttribute('aria-valuenow');
    expect(bar()).not.toHaveAttribute('aria-valuemax');
    expect(bar().querySelector('i')!.style.width).toBe('');
    expect(line()).toBe('3.0 MB');

    // Learned on the way.
    loads[0].opts.onProgress(4 * MB, 8 * MB);
    await tick();
    expect(bar()).not.toHaveClass('ind');
    expect(bar()).toHaveAttribute('aria-valuenow', String(4 * MB));
  });

  it('loads several one at a time, in order, within what is left of the budget', async () => {
    await open([item('a.jpg'), item('b.jpg'), item('c.jpg')]);
    await tick(SHOW_DELAY_MS);
    expect(screen.getByRole('dialog', { name: 'Getting 3 items ready…' })).toBeInTheDocument();
    expect(line()).toBe('1 of 3 · 0 B of 30 MB');
    expect(loads).toHaveLength(1);
    await loaded();
    // The finished file counts by what arrived, 3 bytes here.
    loads[1].opts.onProgress(5 * MB, 10 * MB);
    await tick();
    expect(line()).toBe('2 of 3 · 5.0 MB of 20 MB');
    expect(bar()).toHaveAttribute('aria-valuenow', String(5 * MB + 3));
    await loaded();
    expect(loads.map((l) => l.item.name)).toEqual(['a.jpg', 'b.jpg', 'c.jpg']);
    expect(loads.map((l) => l.opts.maxBytes)).toEqual([MAX_SAVE_BYTES, MAX_SAVE_BYTES - 3, MAX_SAVE_BYTES - 6]);
  });

  it.each([
    [1, '1 selected entry is left out: folders, and file types Photos can\'t take.'],
    [4, '4 selected entries are left out: folders, and file types Photos can\'t take.'],
  ])('says how many were left out: %i', async (skipped, text) => {
    await open(undefined, { skipped });
    await tick(SHOW_DELAY_MS);
    expect(screen.getByText(text)).toBeInTheDocument();
  });

  it('says nothing of it when none were', async () => {
    await open(undefined, { skipped: 0 });
    await tick(SHOW_DELAY_MS);
    expect(screen.getByRole('dialog')).not.toHaveTextContent('left out');
  });
});

describe('sharing', () => {
  it('shares at once while the tap still counts, and closes', async () => {
    activation(true);
    await open([item('a.jpg'), item('b.jpg')]);
    await loaded();
    expect(shares).toHaveLength(0);
    await loaded();
    expect(shares.map((s) => s.files.map((f) => f.name))).toEqual([['a.jpg', 'b.jpg']]);
    expect(screen.queryByRole('dialog')).toBeNull();
    await answer('shared');
    gone();
  });

  it.each([
    [[item('a.jpg')], ['image/jpeg'], 'Save Image'],
    [[item('a.mov')], ['video/quicktime'], 'Save Video'],
    [[item('a.jpg'), item('b.mp4')], ['image/jpeg', 'video/mp4'], 'the Save option'],
  ])('asks for a second tap otherwise', async (items, types, row) => {
    await open(items);
    for (const type of types) await loaded(type);
    // With no dialog delay to wait for.
    expect(screen.getByRole('dialog', { name: 'Ready to save' })).toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent(`Tap Save to Photos, then ${row} in the share sheet.`);
    expect(document.activeElement).toBe(button('Save to Photos'));
    expect(shares).toHaveLength(0);
  });

  it('shares within the click', async () => {
    activation(false);
    await open();
    await loaded();
    fireEvent.click(button('Save to Photos'));
    expect(shareFiles).toHaveBeenCalledOnce();
    expect(shares[0].files.map((f) => f.name)).toEqual(['a.jpg']);
    await tick();
    await answer('shared');
    gone();
  });

  it('asks for the tap without an error when the automatic share is refused', async () => {
    activation(true);
    await open();
    await loaded();
    await answer('blocked');
    expect(screen.getByRole('dialog', { name: 'Ready to save' })).toBeInTheDocument();
    expect(screen.queryByRole('alert')).toBeNull();
    expect(button('Save to Photos')).toBeEnabled();
    expect(document.activeElement).toBe(button('Save to Photos'));
  });

  it('keeps the files when the sheet is dismissed', async () => {
    await open();
    await loaded();
    await click('Save to Photos');
    await answer('dismissed');
    expect(screen.getByRole('dialog', { name: 'Ready to save' })).toBeInTheDocument();
    expect(screen.queryByRole('alert')).toBeNull();
    await click('Save to Photos');
    expect(shares.map((s) => s.files.map((f) => f.name))).toEqual([['a.jpg'], ['a.jpg']]);
    expect(loads).toHaveLength(1);
  });

  it.each(['blocked', 'failed'] as const)('says so when a tapped share is %s, and offers the download', async (o) => {
    await open();
    await loaded();
    expect(screen.queryByRole('button', { name: 'Download instead' })).toBeNull();
    await click('Save to Photos');
    await answer(o);
    expect(screen.getByRole('alert')).toHaveTextContent("The browser didn't open the share sheet.");
    expect(button('Save to Photos')).toBeEnabled();
    await click('Download instead');
    expect(download).toHaveBeenCalledOnce();
    gone();
  });

  it('disables the button while the sheet is up', async () => {
    await open();
    await loaded();
    await click('Save to Photos');
    expect(button('Save to Photos')).toBeDisabled();
    await click('Save to Photos');
    expect(shares).toHaveLength(1);
    await answer('dismissed');
    expect(button('Save to Photos')).toBeEnabled();
  });

  it('leaves a newer save alone when an older share ends', async () => {
    activation(true);
    await open();
    await loaded();
    openSave({ items: [item('b.jpg')], download });
    await tick(SHOW_DELAY_MS);
    await answer('shared');
    expect(screen.getByRole('dialog', { name: 'Getting “b.jpg” ready…' })).toBeInTheDocument();
  });
});

describe('cancelling', () => {
  it('drops the load, and ignores a file that arrives afterwards', async () => {
    activation(true);
    await open();
    await tick(SHOW_DELAY_MS);
    expect(signal().aborted).toBe(false);
    await click('Cancel');
    expect(signal().aborted).toBe(true);
    gone();
    await loaded();
    gone();
    expect(shares).toHaveLength(0);
  });

  it('cancels on Escape, even before the dialog shows', async () => {
    await open();
    press('Escape');
    await tick();
    expect(signal().aborted).toBe(true);
    gone();
  });

  it('ignores a press on the scrim', async () => {
    await open();
    await tick(SHOW_DELAY_MS);
    fireEvent.mouseDown(document.querySelector('.scrim')!);
    await tick();
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(signal().aborted).toBe(false);
  });

  it('closes on a route change', async () => {
    await open();
    go('/other/');
    await tick();
    gone();
    expect(signal().aborted).toBe(true);
  });

  it('closes on a move to another entry of the same archive', async () => {
    go('/d/a.zip?view&entry=a.jpg');
    await open();
    go('/d/a.zip?view&entry=b.jpg');
    await tick();
    gone();
    expect(signal().aborted).toBe(true);
  });

  it('drops the load when unmounted', async () => {
    const r = await open();
    r.unmount();
    expect(signal().aborted).toBe(true);
  });

  it('gives focus back to what had it', async () => {
    await open();
    await tick(SHOW_DELAY_MS);
    expect(document.activeElement).not.toBe(screen.getByText('opener'));
    await click('Cancel');
    expect(document.activeElement).toBe(screen.getByText('opener'));
  });
});

describe('a failed load', () => {
  it.each([
    ['The file is no longer there.', new SaveError('http', 404)],
    ["You're signed out, or not allowed to read this file.", new SaveError('http', 401)],
    ["You're signed out, or not allowed to read this file.", new SaveError('http', 403)],
    ['The server answered 500.', new SaveError('http', 500)],
    ['The server answered with a page, not the file. You may need to sign in again.', new SaveError('not-media', 200)],
    ['The connection dropped.', new SaveError('network')],
  ])('says why: %s', async (reason, error) => {
    await open();
    await failed(error);
    const dialog = screen.getByRole('alertdialog', { name: "Couldn't load “a.jpg”" });
    expect(dialog).toHaveTextContent(reason);
    expect(document.activeElement).toBe(button('Close'));
    await click('Close');
    gone();
  });

  it('tries the failed file again, keeping the ones already loaded', async () => {
    await open([item('a.jpg'), item('b.jpg')]);
    await loaded();
    await failed(new SaveError('network'));
    expect(screen.getByRole('alertdialog', { name: "Couldn't load “b.jpg”" })).toBeInTheDocument();
    await tick(SHOW_DELAY_MS);
    await click('Try again');
    expect(screen.getByRole('dialog', { name: 'Getting 2 items ready…' })).toBeInTheDocument();
    expect(loads.map((l) => l.item.name)).toEqual(['a.jpg', 'b.jpg', 'b.jpg']);
    await loaded();
    await click('Save to Photos');
    expect(shares[0].files.map((f) => f.name)).toEqual(['a.jpg', 'b.jpg']);
  });

  it('offers the download', async () => {
    await open();
    await failed(new SaveError('network'));
    await click('Download instead');
    expect(download).toHaveBeenCalledOnce();
    gone();
  });
});

describe('too large', () => {
  const TITLE = 'Too large to save to Photos';

  it.each([
    [
      'one file',
      [item('a.mov', 1.2 * 1024 * MB)],
      '“a.mov” is 1.2 GB. Save to Photos loads the whole file into memory first, so it stops at 200 MB.',
    ],
    [
      'several',
      [item('a.mov', 700 * MB), item('b.mov', 700 * MB)],
      'These 2 items are 1.4 GB. Save to Photos takes up to 50 items and 200 MB at a time. Select fewer, or download them instead.',
    ],
    [
      'too many',
      Array.from({ length: 51 }, (_, i) => item(`${i}.jpg`, MB)),
      'These 51 items are 51 MB. Save to Photos takes up to 50 items and 200 MB at a time. Select fewer, or download them instead.',
    ],
  ])('is known up front for %s, and loads nothing', async (_, items, text) => {
    await open(items);
    const dialog = screen.getByRole('alertdialog', { name: TITLE });
    expect(dialog).toHaveTextContent(text);
    expect(document.activeElement).toBe(button('Download instead'));
    expect(loadFile).not.toHaveBeenCalled();
    await click('Download instead');
    expect(download).toHaveBeenCalledOnce();
    gone();
  });

  it.each([
    [[item('a.mov', 0)], '“a.mov” is too big. Save to Photos loads'],
    [[item('a.mov', 0), item('b.mov', 0)], 'These 2 items are over 200 MB.'],
  ])('can be found out while loading', async (items, text) => {
    await open(items);
    await failed(new SaveError('too-large', 200));
    expect(screen.getByRole('alertdialog', { name: TITLE })).toHaveTextContent(text);
    await click('Cancel');
    gone();
  });
});
