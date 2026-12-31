import { fireEvent, render, screen, within } from '@solidjs/testing-library';
import { Show } from '@solidjs/web';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ViewerFrame, resetViewer, sameType, setSameType } from '.';
import type { Entry, Op, ZipListing } from '../api/types';
import { mode, navigate, startRouter, viewUrl } from '../app/router';
import { setSingleForTest } from '../app/single';
import { Browser } from '../browser';
import { setFilter, setSort } from '../browser/order';
import { INFO, entry, fakeLayout, go, listing, press, resetAll, settle, stubServer } from '../browser/testutil';
import { dismissToast, toastItems } from '../lib/toast';
import { openSave, type SaveRequest } from '../save';
import { resetSaveSupport } from '../save/photos';
import { clearPreloads } from './preload';
import { folderSiblings, sameTypeFilter, stepIndex } from './siblings';
// The frame loads this lazily. A first import inside a test can outlast its timeout on a busy machine.
import '../viewers/video';

vi.mock('../save', async (orig) => ({ ...(await orig<typeof import('../save')>()), openSave: vi.fn() }));

const D = '/d/';
const png = (name: string, size = 0) => entry(D, name, 'image', { mime: 'image/png', size });
const files = () =>
  listing(D, [
    entry(D, 'sub', 'directory'),
    png('a.png', 30),
    png('b.png', 10),
    entry(D, 'c.txt', 'text', { size: 5 }),
    png('d.png', 20),
  ]);

const ZIP: ZipListing = {
  prefix: 'pics/',
  entries: [
    { name: 'inner', entry: 'pics/inner/', isDir: true, size: 0, compressedSize: 0, mtime: 0, kind: 'directory' },
    { name: 'x.png', entry: 'pics/x.png', isDir: false, size: 4, compressedSize: 4, mtime: 0, kind: 'image' },
    { name: 'y.png', entry: 'pics/y.png', isDir: false, size: 4, compressedSize: 4, mtime: 0, kind: 'image' },
  ],
};

const A = '/arch/';
const archives = () =>
  listing(A, [
    entry(A, 'a.zip', 'archive', { mime: 'application/zip' }),
    entry(A, 'b.zip', 'archive', { mime: 'application/zip' }),
    entry(A, 'notes.txt', 'text'),
  ]);

/** Stubs fetch: listings through the browser's stub, plus zip/list and raw text bodies. */
function server() {
  const base = stubServer({ lists: { [D]: files(), [A]: archives() } });
  const zipCalls: string[] = [];
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const u = new URL(String(input), 'http://x');
    if (u.pathname === '/__serv/api/zip/list') {
      zipCalls.push(u.search);
      return new Response(JSON.stringify(ZIP), { headers: { 'Content-Type': 'application/json' } });
    }
    if (!u.pathname.startsWith('/__serv/')) return new Response('body of ' + u.pathname);
    return base(input, init);
  });
  vi.stubGlobal('fetch', fn);
  return { fetch: fn, zipCalls };
}

const preloaded: string[] = [];
class FakeImage {
  onload: (() => void) | null = null;
  onerror: (() => void) | null = null;
  set src(v: string) {
    preloaded.push(v);
  }
}

let stopRouter: () => void;
beforeEach(() => {
  resetAll();
  resetViewer();
  clearPreloads();
  preloaded.length = 0;
  vi.stubGlobal('Image', FakeImage);
  stopRouter = startRouter();
  for (const t of toastItems()) dismissToast(t.id);
});
afterEach(() => {
  setSingleForTest(false);
  stopRouter();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function open(url: string) {
  const s = server();
  go(url);
  const r = render(() => <ViewerFrame />);
  await settle();
  return { ...r, ...s };
}

/** Opens the header's `⋯` and returns its popover. */
function openMore() {
  fireEvent.click(screen.getByRole('button', { name: 'More' }));
  flush();
  return screen.getByRole('dialog', { name: 'More' });
}
const closeMore = () => {
  fireEvent.keyDown(document.body, { key: 'Escape' });
  flush();
};
const rawHref = () => {
  const more = openMore();
  const href = within(more).getByText('Open raw file').closest('a')?.getAttribute('href');
  closeMore();
  return href;
};
const pos = (c: HTMLElement) => c.querySelector('[data-pos]')?.textContent;
const shownName = (c: HTMLElement) => c.querySelector('[data-name]')?.textContent;
const where = () => decodeURIComponent(location.pathname) + location.search;
// The image viewer is lazy, and its first import can take longer than settle().
const lazyImg = (c: HTMLElement) =>
  vi.waitFor(() => {
    const img = c.querySelector('img.vimg');
    expect(img).not.toBeNull();
    return img as Element;
  });

function pointer(target: Element, type: string, x: number, y = 100, pointerType = 'touch') {
  const e = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y });
  Object.defineProperty(e, 'pointerType', { value: pointerType });
  Object.defineProperty(e, 'pointerId', { value: 1 });
  target.dispatchEvent(e);
  return e;
}
function swipe(target: Element, dx: number, opts: { pointerType?: string } = {}) {
  pointer(target, 'pointerdown', 200, 100, opts.pointerType);
  pointer(target, 'pointermove', 200 + dx / 2, 100, opts.pointerType);
  pointer(target, 'pointerup', 200 + dx, 100, opts.pointerType);
  flush();
}

describe('sibling helpers', () => {
  it('orders files like the browser and drops folders', () => {
    const order = { sort: { key: 'size' as const, dir: 'desc' as const, foldersFirst: true }, filter: 'all' as const };
    expect(folderSiblings(files().entries, order, '/d/a.png').map((e) => e.name)).toEqual([
      'a.png',
      'd.png',
      'b.png',
      'c.txt',
    ]);
  });

  it('ignores a type filter that would hide the current file', () => {
    const order = { sort: { key: 'name' as const, dir: 'asc' as const, foldersFirst: true }, filter: 'images' as const };
    expect(folderSiblings(files().entries, order, '/d/a.png').map((e) => e.name)).toEqual(['a.png', 'b.png', 'd.png']);
    expect(folderSiblings(files().entries, order, '/d/c.txt').map((e) => e.name)).toEqual([
      'a.png',
      'b.png',
      'c.txt',
      'd.png',
    ]);
  });

  it('filters to the current kind when same type is on', () => {
    const all = files().entries.filter((e) => !e.isDir);
    const cur = all[0];
    expect(sameTypeFilter(all, cur, false)).toHaveLength(4);
    expect(sameTypeFilter(all, cur, true).map((e) => e.name)).toEqual(['a.png', 'b.png', 'd.png']);
  });

  it('wraps at both ends', () => {
    expect(stepIndex(3, 1, 4)).toEqual({ index: 0, wrapped: true });
    expect(stepIndex(0, -1, 4)).toEqual({ index: 3, wrapped: true });
    expect(stepIndex(1, 1, 4)).toEqual({ index: 2, wrapped: false });
  });
});

describe('viewer frame', () => {
  it('shows the file with its position among the folder files in browser order', async () => {
    setSort({ key: 'size', dir: 'desc', foldersFirst: true });
    const { container } = await open('/d/b.png?view');
    expect(shownName(container)).toBe('b.png');
    // a (30), d (20), b (10), c (5)
    expect(pos(container)).toBe('3 / 4');
    // The image viewer is lazy, and its first import can take longer than settle().
    await vi.waitFor(() => expect(container.querySelector('img.vimg')).toHaveAttribute('src', '/d/b.png'));
  });

  it('steps with the buttons and the arrow keys', async () => {
    const { container } = await open('/d/a.png?view');
    expect(pos(container)).toBe('1 / 4');
    screen.getByLabelText('Next file (→)').click();
    await settle();
    expect(where()).toBe('/d/b.png?view');
    expect(shownName(container)).toBe('b.png');
    press('ArrowRight');
    await settle();
    expect(where()).toBe('/d/c.txt?view');
    // The code viewer's chunk loads lazily; step once c.txt is showing.
    await vi.waitFor(() => expect(shownName(container)).toBe('c.txt'), { timeout: 5000 });
    press('ArrowLeft');
    await settle();
    expect(where()).toBe('/d/b.png?view');
    screen.getByLabelText('Previous file (←)').click();
    await settle();
    expect(where()).toBe('/d/a.png?view');
  });

  it('keeps the viewer mounted while the kind is unchanged', async () => {
    const { container } = await open('/d/a.png?view');
    const img = await lazyImg(container);
    press('ArrowRight');
    await settle();
    expect(container.querySelector('img.vimg')).toBe(img);
    expect(img).toHaveAttribute('src', '/d/b.png');
  });

  it('pushes a history entry per step, and Back restores the previous file', async () => {
    const push = vi.spyOn(history, 'pushState');
    const { container } = await open('/d/a.png?view');
    press('ArrowRight');
    await settle();
    press('ArrowRight');
    await settle();
    expect(push).toHaveBeenCalledTimes(2);
    // The code viewer's chunk loads lazily.
    await vi.waitFor(() => expect(shownName(container)).toBe('c.txt'), { timeout: 5000 });
    history.back();
    await vi.waitFor(() => expect(where()).toBe('/d/b.png?view'));
    await settle();
    expect(shownName(container)).toBe('b.png');
    expect(pos(container)).toBe('2 / 4');
  });

  it('wraps around at the ends with a toast', async () => {
    const { container } = await open('/d/d.png?view');
    expect(pos(container)).toBe('4 / 4');
    press('ArrowRight');
    await settle();
    expect(where()).toBe('/d/a.png?view');
    expect(toastItems().map((t) => t.message)).toContain('Back to the first file');
    press('ArrowLeft');
    await settle();
    expect(where()).toBe('/d/d.png?view');
  });

  it('same type only filters siblings to the current kind and persists', async () => {
    const { container } = await open('/d/b.png?view');
    openMore();
    const sw = screen.getByRole('switch');
    expect(sw).toHaveAttribute('aria-checked', 'false');
    sw.click();
    flush();
    expect(sw).toHaveAttribute('aria-checked', 'true');
    expect(localStorage.getItem('serv:sameType')).toBe('1');
    expect(sameType()).toBe(true);
    expect(pos(container)).toBe('2 / 3');
    closeMore();
    press('ArrowRight');
    await settle();
    expect(where()).toBe('/d/d.png?view'); // skips c.txt
    setSameType(false);
    flush();
    expect(localStorage.getItem('serv:sameType')).toBe('0');
  });

  it('a horizontal touch swipe of 50px steps; shorter, vertical or mouse drags do not', async () => {
    const { container } = await open('/d/b.png?view');
    const img = await lazyImg(container);
    swipe(img, -40);
    swipe(img, -80, { pointerType: 'mouse' });
    pointer(img, 'pointerdown', 200, 100);
    pointer(img, 'pointerup', 260, 300);
    flush();
    expect(where()).toBe('/d/b.png?view');
    swipe(img, -60);
    await settle();
    expect(where()).toBe('/d/c.txt?view');
    const stage = container.querySelector('.vstage') as Element;
    swipe(stage, 60);
    await settle();
    expect(where()).toBe('/d/b.png?view');
  });

  it('ignores a swipe the viewer called preventDefault on', async () => {
    const { container } = await open('/d/b.png?view');
    const img = await lazyImg(container);
    const consume = (e: Event) => e.preventDefault();
    img.addEventListener('pointermove', consume);
    swipe(img, -100);
    await settle();
    expect(where()).toBe('/d/b.png?view');
    img.removeEventListener('pointermove', consume);
    img.addEventListener('pointerdown', consume);
    swipe(img, -100);
    await settle();
    expect(where()).toBe('/d/b.png?view');
  });

  it('preloads the next image, then the previous one', async () => {
    await open('/d/b.png?view');
    // next is c.txt (text, fetched), previous is a.png
    await settle();
    expect(preloaded).toContain('/d/a.png');
    preloaded.length = 0;
    go('/d/a.png?view');
    await settle();
    expect(preloaded[0]).toBe('/d/b.png');
  });

  it('preloads text-like files with fetch', async () => {
    const { fetch } = await open('/d/b.png?view');
    expect(fetch.mock.calls.map((c) => String(c[0]))).toContain('/d/c.txt');
  });

  it('Download and Open raw point at the file', async () => {
    await open('/d/a.png?view');
    expect(screen.getByLabelText('Download')).toHaveAttribute('href', '/d/a.png?download');
    const raw = within(openMore()).getByText('Open raw file').closest('a');
    expect(raw).toHaveAttribute('href', '/d/a.png');
    expect(raw).toHaveAttribute('target', '_blank');
  });

  it('shows actions a viewer sets', async () => {
    const { container } = await open('/d/page.html?view');
    await settle();
    // The HTML viewer is lazy, and its first import can take longer than settle().
    await vi.waitFor(() =>
      expect(container.querySelector('[data-action=open-page]')).toHaveTextContent('Open page'),
    );
  });

  it('opens the checksum from the menu; Esc closes its popover first, then the viewer', async () => {
    const { fetch } = await open('/d/a.png?view');
    const btn = within(openMore()).getByText('Checksum');
    fetch.mockImplementation(async (input: RequestInfo | URL) =>
      String(input).endsWith('?hash') ? new Response('ab'.repeat(32)) : new Response('x'),
    );
    btn.click();
    await settle();
    expect(screen.getByLabelText('SHA-256')).toHaveValue('ab'.repeat(32));
    fireEvent.keyDown(document.body, { key: 'Escape' });
    flush();
    expect(screen.queryByRole('dialog', { name: 'SHA-256 checksum' })).toBeNull();
    expect(screen.getByRole('button', { name: 'More' })).toHaveFocus();
    expect(mode()).toBe('view');
    fireEvent.keyDown(document.body, { key: 'Escape' });
    flush();
    expect(where()).toBe('/d/');
  });

  it('Close and Esc browse to the parent with the file named in the hash', async () => {
    await open('/d/my%20pic%20%231.png?view');
    screen.getByLabelText('Close viewer (Esc)').click();
    flush();
    expect(location.pathname).toBe('/d/');
    expect(location.hash).toBe('#' + encodeURIComponent('my pic #1.png'));
    go('/d/b.png?view');
    press('Escape');
    expect(location.pathname + location.hash).toBe('/d/#b.png');
  });

  it('closing lands on the browser with the file selected', async () => {
    const restore = fakeLayout();
    server();
    go('/d/d.png?view');
    const { container } = render(() => (
      <>
        <Browser />
        <Show when={mode() === 'view'}>
          <ViewerFrame />
        </Show>
      </>
    ));
    await settle();
    press('ArrowLeft');
    await settle();
    press('Escape');
    await settle();
    expect(container.querySelector('[data-viewer-frame]')).toBeNull();
    expect(container.querySelector('[aria-selected=true]')?.getAttribute('data-path')).toBe('/d/c.txt');
    restore();
  });

  it('a type filter in the browser does not strand the file', async () => {
    setFilter('images');
    const { container } = await open('/d/c.txt?view');
    expect(pos(container)).toBe('3 / 4');
  });
});

describe('the merged header', () => {
  const trail = (c: HTMLElement) =>
    [...c.querySelectorAll<HTMLAnchorElement>('.vpath > a')].map((a) => [a.textContent || 'home', a.getAttribute('href')]);

  it('shows the folders above the file as links, without the file itself', async () => {
    const { container } = await open('/d/a.png?view');
    expect(trail(container)).toEqual([
      ['home', '/'],
      ['d', '/d/'],
    ]);
  });

  it("shows an archive entry's place: the folders, the archive, then the folders inside it", async () => {
    const { container } = await open(viewUrl('/arch/a.zip', 'pics/x.png'));
    expect(trail(container)).toEqual([
      ['home', '/'],
      ['arch', '/arch/'],
      ['a.zip', '/arch/a.zip?view'],
      ['pics', '/arch/a.zip?view&entry=pics%2F'],
    ]);
  });

  it('opens the whole path from the phone line; Escape closes it and not the viewer', async () => {
    await open('/d/a.png?view');
    const btn = screen.getByRole('button', { name: 'Path: /d' });
    fireEvent.click(btn);
    flush();
    const full = screen.getByRole('dialog', { name: 'Full path' });
    expect([...full.querySelectorAll('a')].map((a) => a.getAttribute('href'))).toEqual(['/', '/d/']);
    expect(full).toHaveTextContent('a.png');
    fireEvent.keyDown(document.body, { key: 'Escape' });
    flush();
    expect(screen.queryByRole('dialog', { name: 'Full path' })).toBeNull();
    expect(btn).toHaveFocus();
    expect(mode()).toBe('view');
  });

  it('holds everything the bar hides on a phone, and the file details', async () => {
    await open('/d/a.png?view');
    const more = openMore();
    const narrow = more.querySelector('[data-narrow]') as HTMLElement;
    expect([...narrow.querySelectorAll('.mi')].map((e) => e.textContent)).toEqual([
      'Search this folder',
      'Share',
      'Download',
    ]);
    expect(within(narrow).getByText('Download').closest('a')).toHaveAttribute('href', '/d/a.png?download');
    expect(within(more).getByLabelText(/^Theme:/)).toBeInTheDocument();
    expect(more.querySelector('dl')).toHaveTextContent('Namea.pngSize30 BTypePNG image');
  });

  it("runs the viewer's own actions from the menu, and leaves the bar its icon", async () => {
    const opened = vi.fn();
    vi.stubGlobal('open', opened);
    const { container } = await open('/d/page.html?view');
    await vi.waitFor(() => expect(container.querySelector('[data-action=open-page]')).not.toBeNull());
    const item = openMore().querySelector('[data-item=open-page]') as HTMLElement;
    fireEvent.click(item);
    flush();
    expect(opened).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('dialog', { name: 'More' })).toBeNull();
  });

  it('opens Share from the menu; Escape returns focus to the menu button', async () => {
    await open('/d/a.png?view');
    fireEvent.click(within(openMore()).getByText('Share'));
    flush();
    expect(screen.queryByRole('dialog', { name: 'More' })).toBeNull();
    expect(screen.getByRole('dialog', { name: 'Share link' })).toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: 'Escape' });
    flush();
    expect(screen.queryByRole('dialog', { name: 'Share link' })).toBeNull();
    expect(screen.getByRole('button', { name: 'More' })).toHaveFocus();
    expect(mode()).toBe('view');
  });

  it.each([
    ['an outside press', () => fireEvent.pointerDown(document.body)],
    ['the window losing focus', () => fireEvent.blur(window)],
    ['a step to another file', () => press('ArrowRight')],
  ])('the menu closes on %s', async (_name, act) => {
    await open('/d/a.png?view');
    openMore();
    act();
    await settle();
    expect(screen.queryByRole('dialog', { name: 'More' })).toBeNull();
    expect(mode()).toBe('view');
  });

  it('has one download link in the bar', async () => {
    const { container } = await open('/d/a.png?view');
    expect(container.querySelectorAll('.vtop a[download]')).toHaveLength(1);
  });
});

describe('zip entry mode', () => {
  it('shows the entry from the zip route, with the prefix files as siblings', async () => {
    const { container, zipCalls } = await open(viewUrl('/arch/a.zip', 'pics/x.png'));
    expect(zipCalls[0]).toBe('?path=/arch/a.zip&prefix=pics%2F');
    expect(shownName(container)).toBe('x.png');
    expect(pos(container)).toBe('1 / 2');
    expect(await lazyImg(container)).toHaveAttribute('src', '/__serv/zip/entry?path=/arch/a.zip&entry=pics%2Fx.png');
    press('ArrowRight');
    await settle();
    expect(location.pathname + location.search).toBe(viewUrl('/arch/a.zip', 'pics/y.png'));
    expect(shownName(container)).toBe('y.png');
    expect(zipCalls).toHaveLength(1); // cached
    expect(preloaded).toContain('/__serv/zip/entry?path=/arch/a.zip&entry=pics%2Fy.png');
  });

  it('has no checksum button for a zip entry', async () => {
    await open(viewUrl('/arch/a.zip', 'pics/x.png'));
    expect(within(openMore()).queryByText('Checksum')).toBeNull();
  });

  it('shows the archive viewer, not a zip entry, for a folder inside the archive', async () => {
    const { container, zipCalls } = await open(viewUrl('/arch/a.zip', 'pics/'));
    // The archive viewer is a lazy chunk: give a cold transform time to load it.
    await vi.waitFor(() => expect(container.querySelector('[data-viewer=archive]')).not.toBeNull(), {
      timeout: 5000,
    });
    expect(container.querySelector('[data-viewer=fallback]')).toBeNull();
    expect(shownName(container)).toBe('a.zip');
    expect(zipCalls).toContain('?path=/arch/a.zip&prefix=pics%2F');
  });

  const archiveViewer = (c: HTMLElement) =>
    // The archive viewer is a lazy chunk: give a cold transform time to load it.
    vi.waitFor(() => expect(c.querySelector('[data-viewer=archive]')).not.toBeNull(), { timeout: 5000 });

  it('a folder prefix shows the archive itself, stepping through its parent folder', async () => {
    const { container } = await open('/arch/a.zip?view&entry=docs%2F');
    await archiveViewer(container);
    expect(shownName(container)).toBe('a.zip');
    expect(pos(container)).toBe('1 / 3');
    expect(rawHref()).toBe('/arch/a.zip');
    press('ArrowRight');
    await settle();
    expect(where()).toBe('/arch/b.zip?view');
  });

  it('an empty entry shows the archive itself, not a zip entry', async () => {
    const { container, fetch } = await open('/arch/a.zip?view&entry=');
    await archiveViewer(container);
    expect(container.querySelector('[data-viewer=fallback]')).toBeNull();
    expect(shownName(container)).toBe('a.zip');
    expect(container.querySelector('[data-viewer-frame]')).toHaveAttribute('aria-label', 'Viewer: a.zip');
    expect(pos(container)).toBe('1 / 3');
    expect(rawHref()).toBe('/arch/a.zip');
    expect(fetch.mock.calls.map((c) => String(c[0])).filter((u) => u.includes('/zip/entry'))).toEqual([]);
  });

  it('swaps between a folder prefix and a file entry without a reload', async () => {
    const { container } = await open(viewUrl('/arch/a.zip', 'pics/'));
    await archiveViewer(container);
    go(viewUrl('/arch/a.zip', 'pics/x.png'));
    await settle();
    expect(shownName(container)).toBe('x.png');
    expect(container.querySelector('[data-viewer=archive]')).toBeNull();
    expect(await lazyImg(container)).toHaveAttribute('src', '/__serv/zip/entry?path=/arch/a.zip&entry=pics%2Fx.png');
    expect(pos(container)).toBe('1 / 2');
    go(viewUrl('/arch/a.zip', 'pics/'));
    await settle();
    await archiveViewer(container);
    expect(shownName(container)).toBe('a.zip');
    expect(container.querySelector('img.vimg')).toBeNull();
  });

  it('closes back to the archive', async () => {
    await open(viewUrl('/arch/a.zip', 'pics/x.png'));
    press('Escape');
    expect(location.pathname + location.search).toBe('/arch/a.zip?view');
  });
});

// The audio viewer asks for a track's embedded art only when the folder has no cover image, so it
// has to wait for the listing that says which.
describe('embedded cover art and the folder listing', () => {
  const M = '/m/';
  const track = entry(M, 'a.mp3', 'audio');
  const PROBE = '/__serv/thumb?path=/m/a.mp3&size=512';
  const probed = () => preloaded.filter((u) => u.startsWith('/__serv/thumb'));

  /** Opens the track with `info` answered and the listing held back until `release()`. */
  async function openHeld(entries: Entry[]) {
    const base = stubServer({ lists: { [M]: listing(M, entries) } });
    let release = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        if (new URL(String(input), 'http://x').pathname === '/__serv/api/list') await held;
        return base(input, init);
      }),
    );
    go(viewUrl(track.path));
    const { container } = render(() => <ViewerFrame />);
    // The audio viewer is lazy, and its first import can take longer than settle().
    await vi.waitFor(() => expect(container.querySelector('[data-viewer="audio"]')).not.toBeNull());
    await settle();
    expect(probed()).toEqual([]);
    release();
    await settle();
    return container;
  }

  it('never asks when the folder has a cover image', async () => {
    const container = await openHeld([track, entry(M, 'cover.jpg', 'image')]);
    expect(container.querySelector('.art img')).toHaveAttribute('src', '/m/cover.jpg');
    expect(probed()).toEqual([]);
  });

  it('asks once when the folder has none', async () => {
    await openHeld([track]);
    expect(probed()).toEqual([PROBE]);
  });

  it('asks when the listing fails', async () => {
    stubServer({ lists: { [M]: 500 } });
    go(viewUrl(track.path));
    const { container } = render(() => <ViewerFrame />);
    await vi.waitFor(() => expect(container.querySelector('[data-viewer="audio"]')).not.toBeNull());
    await settle();
    expect(probed()).toEqual([PROBE]);
  });

  it('asks in single-file mode, which has no listing to wait for', async () => {
    setSingleForTest(true);
    stubServer({ info: { ...INFO, rootName: 'a.mp3', file: { ...track, path: '/a.mp3' } }, lists: {} });
    go(viewUrl('/a.mp3'));
    const { container } = render(() => <ViewerFrame />);
    await vi.waitFor(() => expect(container.querySelector('[data-viewer="audio"]')).not.toBeNull());
    await settle();
    expect(probed()).toEqual(['/__serv/thumb?path=/a.mp3&size=512']);
  });
});

describe('single-file mode', () => {
  const F = '/notes.txt';
  const file = entry('/', 'notes.txt', 'text', { size: 2048, mtime: Math.floor(Date.now() / 1000) - 7200 });

  /** Serves `info.file`, a zip for entries, and fails the test if a listing is asked for. */
  async function openSingle(url: string) {
    setSingleForTest(true);
    const base = stubServer({ info: { ...INFO, rootName: 'notes.txt', file }, lists: {} });
    const calls: string[] = [];
    const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = new URL(String(input), 'http://x');
      calls.push(u.pathname);
      if (u.pathname === '/__serv/api/zip/list') {
        return new Response(JSON.stringify(ZIP), { headers: { 'Content-Type': 'application/json' } });
      }
      if (!u.pathname.startsWith('/__serv/')) return new Response('body of ' + u.pathname);
      return base(input, init);
    });
    vi.stubGlobal('fetch', fn);
    go(url);
    const r = render(() => <ViewerFrame />);
    await settle();
    return { ...r, calls };
  }

  it('shows the size and mtime from info.file, without asking for a listing', async () => {
    const { container, calls } = await openSingle(viewUrl(F));
    expect(shownName(container)).toBe('notes.txt');
    const meta = container.querySelector('.vname small')?.textContent ?? '';
    expect(meta).toContain('2.0 KB');
    expect(meta).toContain('Modified');
    expect(calls).not.toContain('/__serv/api/list');
    expect(calls).toContain('/__serv/api/info');
  });

  it('shows the logo where the close button goes, and no path or search', async () => {
    const { container } = await openSingle(viewUrl(F));
    expect(container.querySelector('.vtop .brand')).not.toBeNull();
    expect(container.querySelector('.vtop a.brand')).toBeNull();
    expect(screen.queryByRole('navigation', { name: 'Breadcrumb' })).toBeNull();
    expect(screen.queryByLabelText('Search this folder')).toBeNull();
    expect(screen.getByLabelText('Share')).toBeInTheDocument();
    const more = openMore();
    expect(within(more).queryByText('Search this folder')).toBeNull();
    expect(within(more).getByLabelText(/^Theme:/)).toBeInTheDocument();
  });

  it('has no close button, position group or same-type switch, and Escape does nothing', async () => {
    const { container } = await openSingle(viewUrl(F));
    expect(screen.queryByLabelText(/Close viewer/)).toBeNull();
    expect(container.querySelector('.vpos')).toBeNull();
    expect(within(openMore()).queryByText('Same type only')).toBeNull();
    closeMore();
    press('Escape');
    await settle();
    expect(location.pathname + location.search).toBe(viewUrl(F));
  });

  it('keeps download and open-raw', async () => {
    await openSingle(viewUrl(F));
    expect(screen.getByLabelText('Download')).toHaveAttribute('href', '/notes.txt?download');
    expect(rawHref()).toBe('/notes.txt');
  });

  it('falls back to the name alone when info.file does not match the path', async () => {
    const { container } = await openSingle(viewUrl('/other.txt'));
    expect(shownName(container)).toBe('other.txt');
    expect(container.querySelector('.vname small')?.textContent).not.toContain('2.0 KB');
  });

  it('keeps close, position and the switch for a zip entry, and they stay inside the zip', async () => {
    const { container } = await openSingle(viewUrl('/pics.zip', 'pics/x.png'));
    expect(shownName(container)).toBe('x.png');
    expect(screen.getByLabelText(/Close viewer/)).toBeInTheDocument();
    expect(pos(container)).toBe('1 / 2');
    expect(within(openMore()).getByText('Same type only')).toBeInTheDocument();
    closeMore();
    press('ArrowRight');
    await settle();
    expect(location.pathname + location.search).toBe(viewUrl('/pics.zip', 'pics/y.png'));
    press('Escape');
    await settle();
    expect(location.pathname + location.search).toBe(viewUrl('/pics.zip'));
  });
});

describe('Save to Photos', () => {
  const P = '/p/';
  const photo = () => entry(P, 'a.jpg', 'image', { size: 30, mtime: 1234 });
  const photos = () => [
    photo(),
    entry(P, 'b.mkv', 'video'),
    entry(P, 'c.txt', 'text', { size: 5 }),
    entry(P, 'd.mp4', 'video', { size: 9 }),
  ];
  const saved = () => vi.mocked(openSave).mock.calls.map((c) => c[0] as SaveRequest);

  /** A phone over HTTPS whose share sheet takes files. */
  function stubSupport() {
    vi.stubGlobal('isSecureContext', true);
    vi.stubGlobal('matchMedia', (q: string) => ({
      matches: q === '(pointer: coarse)',
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
    for (const name of ['share', 'canShare']) {
      Object.defineProperty(navigator, name, { configurable: true, value: vi.fn(() => true) });
    }
  }

  beforeEach(() => {
    vi.mocked(openSave).mockClear();
    resetSaveSupport();
  });
  afterEach(() => {
    Reflect.deleteProperty(navigator, 'share');
    Reflect.deleteProperty(navigator, 'canShare');
    resetSaveSupport();
  });

  async function show(url: string) {
    stubServer({ lists: { [P]: listing(P, photos()) } });
    go(url);
    const r = render(() => <ViewerFrame />);
    await settle();
    return r;
  }
  const barButton = () => screen.queryByRole('button', { name: 'Save to Photos' });
  const narrowRows = () =>
    [...openMore().querySelectorAll('[data-narrow] .mi')].map((e) => e.textContent);
  /** Where a click on a new download link would go. */
  /** The links `run` clicks, and in `names` what each calls its file. */
  function clickedDownload(run: () => void, names: string[] = []) {
    const hrefs: (string | null)[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
      hrefs.push(this.getAttribute('href'));
      names.push(this.download);
    });
    run();
    return hrefs;
  }

  it('is not offered where the browser can not share files', async () => {
    await show('/p/a.jpg?view');
    expect(barButton()).toBeNull();
    expect(narrowRows()).not.toContain('Save to Photos');
  });

  it('is in the bar right after Download, and in the menu rows a phone shows', async () => {
    stubSupport();
    await show('/p/a.jpg?view');
    expect(screen.getByLabelText('Download').nextElementSibling).toBe(barButton());
    // A direct `.ibtn` of the actions, which the phone width rule hides.
    expect(barButton()).toHaveClass('ibtn');
    expect(barButton()?.parentElement).toHaveClass('vacts');
    expect(narrowRows()).toEqual(['Search this folder', 'Share', 'Download', 'Save to Photos']);
  });

  it.each(['b.mkv', 'c.txt'])('is not offered for %s', async (name) => {
    stubSupport();
    await show('/p/' + name + '?view');
    expect(barButton()).toBeNull();
    expect(narrowRows()).not.toContain('Save to Photos');
  });

  it('saves the raw file from the bar, with the normal download as the way out', async () => {
    stubSupport();
    await show('/p/a.jpg?view');
    fireEvent.click(barButton()!);
    expect(saved().map((r) => r.items)).toEqual([[{ name: 'a.jpg', url: '/p/a.jpg', size: 30, mtime: 1234 }]]);
    expect(clickedDownload(() => saved()[0].download())).toEqual(['/p/a.jpg?download']);
  });

  it('closes the menu before saving from it, with focus back on its button', async () => {
    stubSupport();
    await show('/p/a.jpg?view');
    fireEvent.click(within(openMore()).getByRole('button', { name: 'Save to Photos' }));
    flush();
    expect(screen.queryByRole('dialog', { name: 'More' })).toBeNull();
    expect(screen.getByRole('button', { name: 'More' })).toHaveFocus();
    expect(saved().map((r) => r.items[0].name)).toEqual(['a.jpg']);
  });

  it('pauses a playing video, so that autoplay does not step away mid-load', async () => {
    stubSupport();
    vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockReturnValue('maybe');
    const pause = vi.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => {});
    const { container } = await show('/p/d.mp4?view');
    // The video viewer is lazy.
    await vi.waitFor(() => expect(container.querySelector('.vstage video')).not.toBeNull(), { timeout: 5000 });
    await settle();
    pause.mockClear();
    fireEvent.click(barButton()!);
    expect(pause).toHaveBeenCalled();
    expect(saved().map((r) => r.items[0].name)).toEqual(['d.mp4']);
  });

  it('saves an image inside an archive from its zip entry', async () => {
    stubSupport();
    server();
    go(viewUrl('/arch/a.zip', 'pics/x.png'));
    render(() => <ViewerFrame />);
    await settle();
    fireEvent.click(barButton()!);
    const url = '/__serv/zip/entry?path=/arch/a.zip&entry=pics%2Fx.png';
    expect(saved()[0].items).toEqual([{ name: 'x.png', url, size: 4, mtime: 0 }]);
    // The zip entry route names no file, so the link has to.
    const names: string[] = [];
    expect(clickedDownload(() => saved()[0].download(), names)).toEqual([url]);
    expect(names).toEqual(['x.png']);
  });

  it('is offered in single-file mode', async () => {
    stubSupport();
    setSingleForTest(true);
    const file = { ...photo(), path: '/a.jpg' };
    stubServer({ info: { ...INFO, rootName: 'a.jpg', file }, lists: {} });
    go(viewUrl('/a.jpg'));
    render(() => <ViewerFrame />);
    await settle();
    fireEvent.click(barButton()!);
    expect(saved()[0].items).toEqual([{ name: 'a.jpg', url: '/a.jpg', size: 30, mtime: 1234 }]);
    expect(narrowRows()).toContain('Save to Photos');
  });
});

describe('edit mode in the frame', () => {
  const T = '/e/';
  const mdFile = (over: Partial<Entry> = {}) => entry(T, 'n.md', 'markdown', { size: 6, ...over });
  const txt = (over: Partial<Entry> = {}) => entry(T, 'c.txt', 'text', { size: 5, ...over });
  const TXT_ZIP: ZipListing = {
    prefix: '',
    entries: [{ name: 't.txt', entry: 't.txt', isDir: false, size: 3, compressedSize: 3, mtime: 0, kind: 'text' }],
  };

  /** A folder with a text file, a Markdown file and a PNG; GET and PUT on the files behave like a disk. */
  function editServer(opts: { can?: Op[]; entries?: Entry[]; maxEdit?: number } = {}) {
    const can = opts.can ?? ['read', 'edit'];
    const entries = opts.entries ?? [txt(), mdFile(), entry(T, 'p.png', 'image', { mime: 'image/png' })];
    const disk: Record<string, string> = { '/e/c.txt': 'hello', '/e/n.md': '# Hi\n' };
    const puts: { name: string; body: string }[] = [];
    const base = stubServer({
      info: { ...INFO, maxEdit: opts.maxEdit ?? 1048576 },
      lists: { [T]: listing(T, entries, can) },
    });
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const u = new URL(String(input), 'http://x');
        if (u.pathname === '/__serv/api/fs/edit' && init?.method === 'PUT') {
          const name = u.searchParams.get('name') ?? '';
          const body = String(init.body);
          puts.push({ name, body });
          disk[T + name] = body;
          const saved = { ...entries.find((e) => e.name === name)!, size: body.length, mtime: 99 };
          return new Response(JSON.stringify(saved), { headers: { ETag: '"v2"', 'Content-Type': 'application/json' } });
        }
        if (u.pathname === '/__serv/api/zip/list') {
          return new Response(JSON.stringify(TXT_ZIP), { headers: { 'Content-Type': 'application/json' } });
        }
        if (u.pathname === '/__serv/zip/entry') return new Response('zip text');
        if (!u.pathname.startsWith('/__serv/') && u.pathname in disk) {
          return new Response(disk[u.pathname], { headers: { ETag: '"v1"' } });
        }
        return base(input, init);
      }),
    );
    return { puts, disk };
  }

  async function show(url: string) {
    go(url);
    const r = render(() => <ViewerFrame />);
    await settle();
    return r;
  }
  const editBtn = (c: HTMLElement) => c.querySelector<HTMLButtonElement>('[data-action="edit"]');
  const lazyEdit = (c: HTMLElement) =>
    vi.waitFor(
      () => {
        expect(editBtn(c)).not.toBeNull();
        return editBtn(c)!;
      },
      { timeout: 5000 },
    );

  it('shows Edit only where the folder grants edit', async () => {
    editServer({ can: ['read', 'upload'] });
    const { container } = await show('/e/c.txt?view');
    await vi.waitFor(() => expect(container.querySelector('[data-viewer="code"]')).not.toBeNull(), { timeout: 5000 });
    await settle();
    expect(editBtn(container)).toBeNull();
  });

  it('shows Edit for text and Markdown files with edit in can', async () => {
    editServer();
    const t = await show('/e/c.txt?view');
    expect(await lazyEdit(t.container)).toBeEnabled();
    t.unmount();
    const m = await show('/e/n.md?view');
    expect(await lazyEdit(m.container)).toBeEnabled();
  });

  it('never offers Edit for a symlink', async () => {
    editServer({ entries: [txt({ isSymlink: true })] });
    const { container } = await show('/e/c.txt?view');
    await vi.waitFor(() => expect(container.querySelector('[data-viewer="code"]')).not.toBeNull(), { timeout: 5000 });
    await settle();
    expect(editBtn(container)).toBeNull();
  });

  it('never offers Edit for a zip entry', async () => {
    editServer();
    const { container } = await show('/e/a.zip?view&entry=t.txt');
    await vi.waitFor(() => expect(container.querySelector('[data-viewer="code"]')).not.toBeNull(), { timeout: 5000 });
    await settle();
    expect(editBtn(container)).toBeNull();
  });

  it('never offers Edit in single-file mode', async () => {
    editServer();
    setSingleForTest(true);
    const { container } = await show('/e/c.txt?view');
    await vi.waitFor(() => expect(container.querySelector('[data-viewer="code"]')).not.toBeNull(), { timeout: 5000 });
    await settle();
    expect(editBtn(container)).toBeNull();
  });

  it('disables Edit over the server cap', async () => {
    editServer({ maxEdit: 3 });
    const { container } = await show('/e/c.txt?view');
    expect(await lazyEdit(container)).toBeDisabled();
  });

  it('shows the saved size in the file details after a save', async () => {
    const { puts } = editServer();
    const { container } = await show('/e/c.txt?view');
    fireEvent.click(await lazyEdit(container));
    const field = (await vi.waitFor(() => screen.getByLabelText('Edit c.txt'))) as HTMLTextAreaElement;
    await settle();
    expect(openMore().querySelector('[data-size]')).toHaveTextContent('5 B');
    closeMore();
    fireEvent.input(field, { target: { value: 'hello, world' } });
    await settle();
    fireEvent.click(container.querySelector('[data-action="save"]')!);
    await settle();
    expect(puts).toEqual([{ name: 'c.txt', body: 'hello, world' }]);
    expect(openMore().querySelector('[data-size]')).toHaveTextContent('12 B');
  });

  describe('stepping while editing', () => {
    const two = () => [txt(), entry(T, 'd.txt', 'text', { size: 5 })];
    const openEditor = async () => {
      const s = editServer({ entries: two() });
      s.disk['/e/d.txt'] = 'other';
      const { container } = await show('/e/c.txt?view');
      fireEvent.click(await lazyEdit(container));
      await vi.waitFor(() => screen.getByLabelText('Edit c.txt'));
      await settle();
      return { ...s, container };
    };

    it('closes the editor on a step to another file, so c.txt can never be saved over d.txt', async () => {
      const { container, puts } = await openEditor();
      screen.getByLabelText('Next file').click();
      await settle();
      expect(where()).toBe('/e/d.txt?view');
      expect(container.querySelector('[data-editor]')).toBeNull();
      expect(screen.queryByLabelText('Edit c.txt')).toBeNull();
      expect(puts).toEqual([]);
    });

    it('closes the editor when the path changes by browser Back, even with unsaved changes', async () => {
      const { container, puts } = await openEditor();
      fireEvent.input(screen.getByLabelText('Edit c.txt'), { target: { value: 'changed' } });
      await settle();
      history.pushState(null, '', '/e/d.txt?view');
      history.back();
      await vi.waitFor(() => expect(where()).toBe('/e/c.txt?view'));
      // Back to c.txt is the same file; go forward to the other one instead.
      history.forward();
      await vi.waitFor(() => expect(where()).toBe('/e/d.txt?view'));
      await settle();
      expect(container.querySelector('[data-editor]')).toBeNull();
      expect(puts).toEqual([]);
    });
  });

  describe('unsaved changes', () => {
    async function dirtyEditor() {
      editServer();
      const { container } = await show('/e/c.txt?view');
      fireEvent.click(await lazyEdit(container));
      const field = (await vi.waitFor(() => screen.getByLabelText('Edit c.txt'))) as HTMLTextAreaElement;
      await settle();
      fireEvent.input(field, { target: { value: 'changed' } });
      await settle();
      for (const t of toastItems()) dismissToast(t.id);
      return { container, field };
    }
    const blocked = () => toastItems().some((t) => /Save or discard/.test(t.message));

    it('blocks close, Esc, stepping and navigate', async () => {
      const { container } = await dirtyEditor();
      screen.getByLabelText('Close viewer (Esc)').click();
      await settle();
      expect(blocked()).toBe(true);
      expect(where()).toBe('/e/c.txt?view');
      for (const t of toastItems()) dismissToast(t.id);
      press('Escape');
      await settle();
      expect(blocked()).toBe(true);
      for (const t of toastItems()) dismissToast(t.id);
      screen.getByLabelText('Next file').click();
      await settle();
      expect(blocked()).toBe(true);
      press('ArrowRight');
      await settle();
      navigate('/e/n.md?view');
      await settle();
      expect(where()).toBe('/e/c.txt?view');
      expect(shownName(container)).toBe('c.txt');
    });

    it('blocks the links in the path', async () => {
      const { container } = await dirtyEditor();
      fireEvent.click(container.querySelector('.vpath > a.last') as Element);
      await settle();
      expect(blocked()).toBe(true);
      expect(where()).toBe('/e/c.txt?view');
    });

    it('unlocks once the editor is closed', async () => {
      const { container } = await dirtyEditor();
      fireEvent.click(container.querySelector('[data-action="done"]')!);
      await settle();
      fireEvent.click(screen.getByRole('button', { name: 'Discard' }));
      await settle();
      expect(container.querySelector('[data-editor]')).toBeNull();
      for (const t of toastItems()) dismissToast(t.id);
      navigate('/e/n.md?view');
      await settle();
      expect(where()).toBe('/e/n.md?view');
      expect(blocked()).toBe(false);
    });

    it('unlocks after a save', async () => {
      const { container } = await dirtyEditor();
      fireEvent.click(container.querySelector('[data-action="save"]')!);
      await settle();
      navigate('/e/n.md?view');
      await settle();
      expect(where()).toBe('/e/n.md?view');
    });
  });
});
