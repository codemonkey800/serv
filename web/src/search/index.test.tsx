import { fireEvent, render, screen, within } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry, Op, SearchResponse, SearchResult } from '../api/types';
import { mode, path, syncRoute } from '../app/router';
import { Browser } from '../browser';
import { closeEntryDialog } from '../browser/EntryDialogs';
import { browserOrder, setFilter } from '../browser/order';
import { cursor } from '../browser/selection';
import { entry, fakeLayout, INFO, listing, resetAll } from '../browser/testutil';
import { dismissToast, toastItems } from '../lib/toast';
import { WriteLayer } from '../write';
import {
  DEBOUNCE_MS,
  HIDDEN_KEY,
  RETRY_MS,
  SearchPalette,
  highlight,
  parentOf,
  resetSearch,
  revealUrl,
} from './index';

const res = (p: string, indices: number[] = [], isDir = false): SearchResult => {
  const name = p.replace(/\/$/, '').split('/').pop() ?? '';
  return { path: p, name, kind: isDir ? 'directory' : 'video', isDir, score: 1, indices, size: 0, mtime: 0 };
};

interface Call {
  url: URL;
  signal: AbortSignal | undefined;
}
let calls: Call[] = [];
let respond: (url: URL) => SearchResponse | Promise<SearchResponse>;

function stubFetch() {
  vi.stubGlobal(
    'fetch',
    vi.fn((input: string, init?: RequestInit) => {
      const url = new URL(input, 'http://x');
      const signal = init?.signal ?? undefined;
      calls.push({ url, signal });
      return new Promise<Response>((resolve, reject) => {
        signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
        void Promise.resolve(respond(url)).then((body) =>
          resolve(new Response(JSON.stringify(body), { status: 200 })),
        );
      });
    }),
  );
}

function press(key: string, init: KeyboardEventInit = {}, target: EventTarget = document.activeElement ?? document.body) {
  const ev = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(ev);
  flush();
  return ev;
}

const input = () => screen.getByRole('combobox', { name: 'Search' }) as HTMLInputElement;

function type(value: string) {
  fireEvent.input(input(), { target: { value } });
  flush();
}

/** Lets fetch promises and Solid updates settle. */
async function settle() {
  for (let i = 0; i < 5; i++) await Promise.resolve();
  await vi.advanceTimersByTimeAsync(0);
  flush();
}

async function openAndSearch(q: string) {
  press('/', {}, document.body);
  type(q);
  await vi.advanceTimersByTimeAsync(DEBOUNCE_MS);
  await settle();
}

beforeEach(() => {
  vi.useFakeTimers();
  calls = [];
  respond = () => ({ results: [], truncated: false, indexing: false, filters: [] });
  stubFetch();
  localStorage.clear();
  history.replaceState(null, '', '/photos/2024/');
  syncRoute();
  resetSearch();
  flush();
});
afterEach(() => {
  resetSearch();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('helpers', () => {
  it('highlights name chars from path indices', () => {
    // "/a/tram.mp4": t=3 r=4 a=5 m=6
    expect(highlight('/a/tram.mp4', 'tram.mp4', [1, 3, 4, 6])).toEqual([
      { text: 'tr', hit: true },
      { text: 'a', hit: false },
      { text: 'm', hit: true },
      { text: '.mp4', hit: false },
    ]);
  });

  it('counts code points and ignores a folder trailing slash', () => {
    expect(highlight('/ü/é😀x/', 'é😀x', [4, 5])).toEqual([
      { text: 'é', hit: false },
      { text: '😀x', hit: true },
    ]);
  });

  it('finds the parent folder and builds a reveal URL', () => {
    expect(parentOf('/a/b c/f#1.mp4')).toBe('/a/b c/');
    expect(parentOf('/top.txt')).toBe('/');
    expect(parentOf('/a/sub/')).toBe('/a/');
    expect(revealUrl(res('/a/b c/f#1.mp4'))).toBe('/a/b%20c/#f%231.mp4');
  });
});

describe('SearchPalette', () => {
  it('opens with / and with Cmd/Ctrl+K, and focuses the input', () => {
    render(() => <SearchPalette />);
    expect(screen.queryByRole('dialog')).toBeNull();
    press('/', {}, document.body);
    expect(screen.getByRole('dialog', { name: 'Search' })).toBeInTheDocument();
    expect(document.activeElement).toBe(input());
    press('Escape');
    expect(screen.queryByRole('dialog')).toBeNull();

    press('k', { metaKey: true }, document.body);
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    press('Escape');
    press('k', { ctrlKey: true }, document.body);
    expect(screen.getByRole('dialog')).toBeInTheDocument();
  });

  it('does not open on / while typing in another input', () => {
    render(() => (
      <>
        <input data-testid="other" />
        <SearchPalette />
      </>
    ));
    const other = screen.getByTestId('other');
    other.focus();
    press('/', {}, other);
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('debounces by 80 ms and sends limit, path and hidden', async () => {
    localStorage.setItem(HIDDEN_KEY, '1');
    render(() => <SearchPalette />);
    press('/', {}, document.body);
    type('t');
    type('tr');
    type('trm');
    await vi.advanceTimersByTimeAsync(DEBOUNCE_MS - 1);
    expect(calls).toHaveLength(0);
    await vi.advanceTimersByTimeAsync(1);
    expect(calls).toHaveLength(1);
    const u = calls[0].url;
    expect(u.pathname).toBe('/__serv/api/search');
    expect(u.searchParams.get('q')).toBe('trm');
    expect(u.searchParams.get('limit')).toBe('200');
    expect(u.searchParams.get('path')).toBe('/photos/2024/');
    expect(u.searchParams.get('hidden')).toBe('1');
  });

  it('leaves hidden off when the browser toggle is off', async () => {
    render(() => <SearchPalette />);
    await openAndSearch('x');
    expect(calls[0].url.searchParams.has('hidden')).toBe(false);
  });

  it('aborts the request in flight on the next keystroke', async () => {
    let release!: () => void;
    respond = () =>
      new Promise((r) => {
        release = () => r({ results: [res('/photos/old.mp4')], truncated: false, indexing: false, filters: [] });
      });
    render(() => <SearchPalette />);
    await openAndSearch('a');
    expect(calls).toHaveLength(1);
    type('ab');
    expect(calls[0].signal?.aborted).toBe(true);
    release();
    await settle();
    expect(screen.queryByText('old.mp4')).toBeNull();
    await vi.advanceTimersByTimeAsync(DEBOUNCE_MS);
    expect(calls).toHaveLength(2);
    expect(calls[1].url.searchParams.get('q')).toBe('ab');
  });

  it('renders matches with marks, the dimmed folder and a kind icon', async () => {
    respond = () => ({
      results: [res('/photos/2024/tram-28.mp4', [13, 14, 16, 18, 19])],
      truncated: false,
      indexing: false,
      filters: [],
    });
    const { container } = render(() => <SearchPalette />);
    await openAndSearch('trm28');
    const row = screen.getByRole('option');
    expect(Array.from(row.querySelectorAll('mark')).map((m) => m.textContent)).toEqual(['tr', 'm', '28']);
    expect(row.querySelector('b')?.textContent).toBe('tram-28.mp4');
    expect(row.querySelector('small')?.textContent).toBe('photos/2024');
    expect(row.querySelector('svg.glyph')).not.toBeNull();
    expect(container.ownerDocument.querySelector('.pal-none')).toBeNull();
  });

  it('shows "No matches" for an empty result', async () => {
    render(() => <SearchPalette />);
    await openAndSearch('zzqx');
    expect(screen.getByText('No matches')).toBeInTheDocument();
  });

  it('shows Indexing… and retries every 500 ms until the index is ready', async () => {
    let n = 0;
    respond = () =>
      ++n < 3
        ? { results: [], truncated: false, indexing: true, filters: [] }
        : { results: [res('/photos/a.mp4', [8])], truncated: false, indexing: false, filters: [] };
    render(() => <SearchPalette />);
    await openAndSearch('a');
    expect(calls).toHaveLength(1);
    expect(screen.getByText('Indexing…')).toBeInTheDocument();
    expect(screen.queryByText('No matches')).toBeNull();
    await vi.advanceTimersByTimeAsync(RETRY_MS - 1);
    expect(calls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    await settle();
    expect(calls).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(RETRY_MS);
    await settle();
    expect(calls).toHaveLength(3);
    expect(screen.queryByText('Indexing…')).toBeNull();
    expect(screen.getByRole('option')).toBeInTheDocument();
    await vi.advanceTimersByTimeAsync(RETRY_MS * 3);
    expect(calls).toHaveLength(3);
  });

  it('stops retrying when closed', async () => {
    respond = () => ({ results: [], truncated: false, indexing: true, filters: [] });
    render(() => <SearchPalette />);
    await openAndSearch('a');
    press('Escape');
    await vi.advanceTimersByTimeAsync(RETRY_MS * 4);
    expect(calls).toHaveLength(1);
  });

  it('moves with arrows and Ctrl+N/P, wrapping around', async () => {
    respond = () => ({
      results: [res('/photos/a.mp4'), res('/photos/b.mp4'), res('/photos/c.mp4')],
      truncated: false,
      indexing: false,
      filters: [],
    });
    render(() => <SearchPalette />);
    await openAndSearch('x');
    const sel = () => screen.getAllByRole('option').findIndex((o) => o.getAttribute('aria-selected') === 'true');
    expect(sel()).toBe(0);
    press('ArrowDown');
    expect(sel()).toBe(1);
    press('n', { ctrlKey: true });
    expect(sel()).toBe(2);
    press('ArrowDown');
    expect(sel()).toBe(0);
    press('ArrowUp');
    expect(sel()).toBe(2);
    press('p', { ctrlKey: true });
    expect(sel()).toBe(1);
    expect(input().getAttribute('aria-activedescendant')).toBe('pal-opt-1');
  });

  it('Enter views a file and browses a folder', async () => {
    respond = () => ({
      results: [res('/photos/a b.mp4'), res('/photos/sub/', [], true)],
      truncated: false,
      indexing: false,
      filters: [],
    });
    render(() => <SearchPalette />);
    await openAndSearch('x');
    press('Enter');
    expect(location.pathname + location.search).toBe('/photos/a%20b.mp4?view');
    expect(screen.queryByRole('dialog')).toBeNull();

    press('/', {}, document.body);
    await settle();
    press('ArrowDown');
    press('Enter');
    expect(location.pathname + location.search).toBe('/photos/sub/');
    expect(path()).toBe('/photos/sub/');
  });

  it('Cmd/Ctrl+Enter opens the containing folder with the file selected', async () => {
    respond = () => ({ results: [res('/photos/2024/deep/f#1.mp4')], truncated: false, indexing: false, filters: [] });
    render(() => <SearchPalette />);
    await openAndSearch('f');
    press('Enter', { metaKey: true });
    expect(location.pathname).toBe('/photos/2024/deep/');
    expect(location.search).toBe('');
    expect(location.hash).toBe('#f%231.mp4');
    expect(screen.queryByRole('dialog')).toBeNull();

    history.replaceState(null, '', '/');
    syncRoute();
    press('/', {}, document.body);
    await settle();
    press('Enter', { ctrlKey: true });
    expect(location.pathname).toBe('/photos/2024/deep/');
  });

  it('the scope toggle drops path for Everywhere and re-runs the search', async () => {
    render(() => <SearchPalette />);
    await openAndSearch('x');
    expect(calls[0].url.searchParams.get('path')).toBe('/photos/2024/');
    const everywhere = screen.getByRole('radio', { name: 'Everywhere' });
    expect(screen.getByRole('radio', { name: 'This folder' })).toHaveAttribute('aria-checked', 'true');
    fireEvent.click(everywhere);
    await settle();
    expect(everywhere).toHaveAttribute('aria-checked', 'true');
    expect(calls).toHaveLength(2);
    expect(calls[1].url.searchParams.has('path')).toBe(false);
    fireEvent.click(screen.getByRole('radio', { name: 'This folder' }));
    await settle();
    expect(calls[2].url.searchParams.get('path')).toBe('/photos/2024/');
  });

  it('Esc closes and restores focus to the element that had it', () => {
    render(() => (
      <>
        <button data-testid="before">b</button>
        <SearchPalette />
      </>
    ));
    const before = screen.getByTestId('before');
    before.focus();
    press('/', {}, before);
    expect(document.activeElement).toBe(input());
    press('Escape');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.activeElement).toBe(before);
  });

  it('takes the dialog scope while open, so browser shortcuts do not fire', async () => {
    const { useShortcut } = await import('../lib/keys');
    const j = vi.fn();
    const off = useShortcut('j', j, { scope: 'browser' });
    render(() => <SearchPalette />);
    press('/', {}, document.body);
    press('j', {}, document.body);
    expect(j).not.toHaveBeenCalled();
    press('Escape');
    press('j', {}, document.body);
    expect(j).toHaveBeenCalledTimes(1);
    off();
  });
});

describe('search filters', () => {
  const HOUR = 3_600_000;
  const answer = (results: SearchResult[], filters: string[]): SearchResponse => ({
    results,
    truncated: false,
    indexing: false,
    filters,
  });
  const chips = () => {
    const group = screen.queryByRole('group', { name: 'Active filters' });
    return Array.from(group?.querySelectorAll('.chip') ?? []).map((c) => c.textContent);
  };
  const tip = () => document.querySelector('.pal-tip');

  async function typeAndSettle(q: string) {
    type(q);
    await vi.advanceTimersByTimeAsync(DEBOUNCE_MS);
    await settle();
  }

  it('sends filter text to the server unchanged', async () => {
    render(() => <SearchPalette />);
    await openAndSearch('tram size:>100mb');
    expect(calls[0].url.searchParams.get('q')).toBe('tram size:>100mb');
  });

  it('shows a chip for each filter the server understood', async () => {
    respond = (url) => answer([], url.searchParams.get('q') === 'x' ? [] : ['size:>100mb', 'newer:7d']);
    render(() => <SearchPalette />);
    await openAndSearch('SIZE:>100MB newer:7d');
    expect(screen.getByRole('group', { name: 'Active filters' })).toBeInTheDocument();
    expect(chips()).toEqual(['size:>100mb', 'newer:7d']);
    await typeAndSettle('x');
    expect(screen.queryByRole('group', { name: 'Active filters' })).toBeNull();
    expect(document.querySelector('.chip')).toBeNull();
  });

  it('shows a tip about filters only while the query is empty', async () => {
    render(() => <SearchPalette />);
    press('/', {}, document.body);
    expect(tip()).toHaveTextContent('Filter with size:>100mb or newer:7d');
    expect(tip()).toHaveClass('hide-sm');
    await typeAndSettle('a');
    expect(tip()).toBeNull();
    await typeAndSettle('');
    expect(tip()).not.toBeNull();
  });

  it('shows size and time on filtered rows, and no size for a folder', async () => {
    const now = Date.now();
    const file = { ...res('/photos/big.mp4'), size: 1.5 * 1024 * 1024, mtime: now - 2 * HOUR };
    const folder = { ...res('/photos/sub/', [], true), mtime: now - 3 * HOUR };
    const undated = { ...res('/photos/old.mp4'), size: 2048 };
    respond = () => answer([file, folder, undated], ['newer:7d']);
    render(() => <SearchPalette />);
    await openAndSearch('newer:7d');
    const rows = screen.getAllByRole('option');
    expect(rows.map((r) => r.querySelector('.pm')?.textContent)).toEqual(['1.5 MB · 2 h ago', '3 h ago', '2.0 KB']);
    expect(rows.every((r) => r.classList.contains('meta'))).toBe(true);
  });

  it('leaves rows of a name-only search as they were', async () => {
    respond = () => answer([{ ...res('/photos/a.mp4'), size: 10, mtime: Date.now() }], []);
    render(() => <SearchPalette />);
    await openAndSearch('a');
    const row = screen.getByRole('option');
    expect(row.querySelector('.pm')).toBeNull();
    expect(row.className).toBe('pr on');
  });

  it('marks only the indices the server sent, never filter text', async () => {
    respond = (url) =>
      url.searchParams.get('q') === 'size:>0'
        ? answer([res('/photos/size-0.mp4')], ['size:>0'])
        : answer([res('/photos/size-report.mp4', [13, 14, 15, 16, 17, 18])], ['size:>0']);
    render(() => <SearchPalette />);
    await openAndSearch('size:>0');
    expect(screen.getByRole('option').querySelector('mark')).toBeNull();
    await typeAndSettle('report size:>0');
    const row = screen.getByRole('option');
    expect(Array.from(row.querySelectorAll('mark')).map((m) => m.textContent)).toEqual(['report']);
    expect(row.textContent).not.toContain('size:>0');
  });

  it('clears the chips when the query is emptied and when a request fails', async () => {
    respond = () => answer([], ['size:>0']);
    render(() => <SearchPalette />);
    await openAndSearch('size:>0');
    expect(chips()).toEqual(['size:>0']);
    await typeAndSettle('');
    expect(chips()).toEqual([]);
    expect(tip()).not.toBeNull();

    await typeAndSettle('size:>0');
    expect(chips()).toEqual(['size:>0']);
    vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new TypeError('down'))));
    await typeAndSettle('size:>1');
    expect(screen.getByRole('alert')).toBeInTheDocument();
    expect(chips()).toEqual([]);
  });
});

describe('the menu on a result', () => {
  const HERE = '/photos/2024/';
  const ALL: Op[] = ['read', 'upload', 'mkdir', 'rename', 'delete', 'edit'];
  const note = entry(HERE, 'note.txt', 'text', { size: 5, mtime: 1 });
  const link = entry(HERE, 'link.txt', 'text', { size: 5, isSymlink: true, linkTarget: '/x.txt' });
  const sub = entry(HERE, 'sub', 'directory');
  const hit = (e: Entry): SearchResult => ({ ...res(e.path, [], e.isDir), kind: e.kind, size: e.size, mtime: e.mtime });
  const elsewhere: SearchResult = { ...res('/music/far.txt'), kind: 'text', size: 5 };

  let results: SearchResult[];
  let restoreLayout: () => void;
  let copied: string[];

  beforeEach(() => {
    resetAll();
    closeEntryDialog();
    for (const t of toastItems()) dismissToast(t.id);
    restoreLayout = fakeLayout();
    results = [hit(note), elsewhere];
    respond = (url) => {
      const answer: Record<string, unknown> = {
        '/__serv/api/info': { ...INFO, writable: true },
        '/__serv/api/list': listing(HERE, [sub, link, note], ALL),
        '/__serv/api/size': { bytes: 0, files: 0, partial: false },
        '/__serv/api/search': { results, truncated: false, indexing: false, filters: [] },
      };
      return (answer[url.pathname] ?? {}) as SearchResponse;
    };
    copied = [];
    vi.stubGlobal('isSecureContext', true);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText: vi.fn(async (t: string) => void copied.push(t)) } });
  });
  afterEach(() => {
    closeEntryDialog();
    vi.runOnlyPendingTimers();
    restoreLayout();
    vi.restoreAllMocks();
  });

  async function show(q = 'x') {
    render(() => (
      <div class="app">
        <Browser />
        <WriteLayer />
        <SearchPalette />
      </div>
    ));
    await settle();
    await settle();
    await openAndSearch(q);
  }

  const palette = () => screen.queryByRole('dialog', { name: 'Search' });
  const row = (name: string) =>
    screen.getAllByRole('option').find((o) => o.closest('.pal') && o.querySelector('b')?.textContent === name)!;
  const menu = () => screen.queryByRole('menu', { name: /^Actions for / });
  const labels = () => within(menu()!).getAllByRole('menuitem').map((b) => b.querySelector('.mi-l')!.textContent);
  const item = (label: string) =>
    within(menu()!)
      .getAllByRole('menuitem')
      .find((b) => b.querySelector('.mi-l')!.textContent === label)!;

  function rightClick(name: string, init: MouseEventInit = {}) {
    const ev = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 50, ...init });
    row(name).dispatchEvent(ev);
    flush();
    return ev;
  }

  async function pick(name: string, label: string) {
    rightClick(name);
    fireEvent.click(item(label));
    flush();
    await settle();
    await settle();
  }

  const READ = ['Open', 'Open in new tab', 'Open raw file', 'Show in folder', 'Download', 'Copy download command', 'Copy link', 'Copy path', 'Share…', 'Checksum', 'Details'];
  const WRITE = ['Edit', 'Rename', 'Move to…', 'Copy to…', 'Duplicate', 'Delete'];

  it('a right-click opens the menu of that result and makes it the active one', async () => {
    await show();
    const ev = rightClick('far.txt');
    expect(ev.defaultPrevented).toBe(true);
    expect(menu()).toHaveAttribute('aria-label', 'Actions for far.txt');
    expect(row('far.txt')).toHaveAttribute('aria-selected', 'true');
    // The pointer crossing other rows on its way to the menu leaves the highlight alone.
    fireEvent.mouseMove(row('note.txt'));
    flush();
    expect(row('far.txt')).toHaveAttribute('aria-selected', 'true');
    expect(palette()).toBeInTheDocument();
  });

  it('Shift+right-click leaves the menu to the browser', async () => {
    await show();
    expect(rightClick('note.txt', { shiftKey: true }).defaultPrevented).toBe(false);
    expect(menu()).toBeNull();
  });

  it('a result in another folder only has the read actions and Show in folder', async () => {
    await show();
    rightClick('far.txt');
    expect(labels()).toEqual(READ);
  });

  it('a result in the browsed folder has the write actions too', async () => {
    await show();
    rightClick('note.txt');
    expect(labels()).toEqual(expect.arrayContaining([...READ, ...WRITE]));
    expect(item('Show in folder').querySelector('small')).toHaveTextContent('Ctrl+↵');
  });

  it('a folder result has no Upload here…, having no row to upload from', async () => {
    results = [hit(sub)];
    await show();
    rightClick('sub');
    expect(labels()).toContain('Rename');
    expect(labels()).not.toContain('Upload here…');
  });

  it('a symlink in the browsed folder is read from the listing, so it is not offered Edit', async () => {
    results = [hit(link)];
    await show();
    rightClick('link.txt');
    expect(labels()).not.toContain('Edit');
    expect(labels()).not.toContain('Duplicate');
    expect(labels()).toContain('Rename');
  });

  it('a result the listing does not have is not offered what needs a row', async () => {
    results = [hit(entry(HERE, 'new.txt'))];
    await show();
    rightClick('new.txt');
    for (const label of ['Edit', 'Rename', 'Move to…', 'Duplicate', 'Delete']) expect(labels()).not.toContain(label);
    expect(labels()).toContain('Show in folder');
  });

  it('Show in folder closes the palette and goes to the result', async () => {
    await show();
    await pick('far.txt', 'Show in folder');
    expect(palette()).toBeNull();
    expect(location.pathname + location.hash).toBe('/music/#far.txt');
  });

  it.each([
    ['Open', () => expect(location.pathname + location.search).toBe('/music/far.txt?view')],
    ['Copy path', () => expect(copied).toEqual(['/music/far.txt'])],
    ['Details', () => expect(screen.getByRole('dialog', { name: 'Details of far.txt' })).toBeInTheDocument()],
  ])('%s closes the palette and acts on the result', async (label, check) => {
    await show();
    await pick('far.txt', label);
    expect(palette()).toBeNull();
    expect(menu()).toBeNull();
    check();
  });

  it('gives focus back to what opened the palette once a dialog from the menu closes', async () => {
    render(() => (
      <div class="app">
        <button data-testid="before">b</button>
        <Browser />
        <SearchPalette />
      </div>
    ));
    await settle();
    screen.getByTestId('before').focus();
    await openAndSearch('x');
    await pick('far.txt', 'Details');
    fireEvent.click(within(screen.getByRole('dialog', { name: 'Details of far.txt' })).getByRole('button', { name: 'Close' }));
    flush();
    expect(document.activeElement).toBe(screen.getByTestId('before'));
  });

  it('Rename selects the row and edits it, even when the type filter hid it', async () => {
    await show();
    setFilter('folders');
    flush();
    await pick('note.txt', 'Rename');
    expect(palette()).toBeNull();
    expect(browserOrder().filter).toBe('all');
    expect(cursor()).toBe(note.path);
    const field = screen.getByRole('textbox', { name: /rename/i });
    expect(field).toHaveValue('note.txt');
    expect(document.activeElement).toBe(field);
  });

  it('a change picked while a file is open closes the viewer first', async () => {
    history.replaceState(null, '', note.path + '?view');
    syncRoute();
    await show();
    await pick('note.txt', 'Delete');
    expect(mode()).toBe('browse');
    expect(path()).toBe(HERE);
    expect(screen.getByRole('alertdialog', { name: /note\.txt/ })).toBeInTheDocument();
  });

  it('a read action leaves the open file alone', async () => {
    history.replaceState(null, '', note.path + '?view');
    syncRoute();
    await show();
    await pick('note.txt', 'Copy path');
    expect(mode()).toBe('view');
    expect(copied).toEqual([note.path]);
  });

  it.each([
    ['shift+F10', 'F10', { shiftKey: true }],
    ['the Menu key', 'ContextMenu', {}],
  ])('%s opens the menu of the active result, which takes the keys', async (_, key, init) => {
    await show();
    press('ArrowDown');
    press(key, init);
    expect(menu()).toHaveAttribute('aria-label', 'Actions for far.txt');
    expect(document.activeElement).toBe(item('Open'));
    press('ArrowDown');
    expect(document.activeElement).toBe(item('Open in new tab'));
    press('ArrowUp');
    press('ArrowUp');
    expect(document.activeElement).toBe(item('Details'));
    expect(row('far.txt')).toHaveAttribute('aria-selected', 'true');

    press('Escape');
    expect(menu()).toBeNull();
    expect(palette()).toBeInTheDocument();
    expect(document.activeElement).toBe(input());
    // The palette has its keys back.
    press('ArrowUp');
    expect(row('note.txt')).toHaveAttribute('aria-selected', 'true');
  });

  it('closing a right-click menu returns focus to the field', async () => {
    await show();
    // A real press on a row takes focus off the field before the menu opens.
    input().blur();
    rightClick('note.txt');
    press('Escape');
    expect(document.activeElement).toBe(input());
  });

  it('gets focus back to the field when the menu closes without returning it', async () => {
    await show();
    rightClick('note.txt');
    fireEvent.blur(window);
    flush();
    expect(menu()).toBeNull();
    expect(document.activeElement).toBe(input());
  });

  it('a press on the scrim closes the menu only, and the next one the palette', async () => {
    await show();
    rightClick('note.txt');
    const scrim = document.querySelector<HTMLElement>('.pal-wrap')!;
    const press1 = () => {
      fireEvent.pointerDown(scrim);
      flush();
      const notCancelled = fireEvent.mouseDown(scrim);
      flush();
      return notCancelled;
    };
    expect(press1()).toBe(false);
    expect(menu()).toBeNull();
    expect(palette()).toBeInTheDocument();
    press1();
    expect(palette()).toBeNull();
  });

  it('is a sheet on a phone, and its scrim closes the sheet only', async () => {
    vi.stubGlobal('matchMedia', (q: string) => ({ matches: q === '(pointer: coarse)', addEventListener() {}, removeEventListener() {} }));
    await show();
    rightClick('note.txt');
    expect(menu()).toHaveClass('sheet');
    const scrim = document.querySelector<HTMLElement>('.sheet-scrim')!;
    fireEvent.pointerDown(scrim);
    fireEvent.click(scrim);
    flush();
    expect(menu()).toBeNull();
    expect(palette()).toBeInTheDocument();
  });

  const down = (name: string, pointerType = 'touch') =>
    fireEvent.pointerDown(row(name), { pointerType, pointerId: 1, clientX: 20, clientY: 20 });
  const up = (name: string) => fireEvent.pointerUp(row(name), { pointerType: 'touch', pointerId: 1 });
  const hold = async (ms: number) => {
    await vi.advanceTimersByTimeAsync(ms);
    flush();
  };

  it('a long press opens the menu of the result, and lifting the finger does not open it', async () => {
    await show();
    down('far.txt');
    await hold(499);
    expect(menu()).toBeNull();
    await hold(1);
    expect(menu()).toHaveAccessibleName('Actions for far.txt');
    expect(row('far.txt')).toHaveAttribute('aria-selected', 'true');
    up('far.txt');
    fireEvent.click(row('far.txt'));
    flush();
    expect(palette()).toBeInTheDocument();
    expect(menu()).toBeInTheDocument();
    expect(mode()).toBe('browse');
  });

  it("takes Android's menu event for a touch as the long press, once", async () => {
    await show();
    down('far.txt');
    const ev = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 20, clientY: 20 });
    row('far.txt').dispatchEvent(ev);
    flush();
    expect(ev.defaultPrevented).toBe(true);
    const first = menu();
    expect(first).toHaveAccessibleName('Actions for far.txt');
    await hold(500);
    expect(menu()).toBe(first);
  });

  it.each([
    ['a tap', () => up('far.txt')],
    ['a drift', () => fireEvent.pointerMove(row('far.txt'), { pointerType: 'touch', pointerId: 1, clientX: 20, clientY: 40 })],
    ['a scroll', () => fireEvent.scroll(screen.getByRole('listbox', { name: 'Results' }))],
    ['a cancelled touch', () => fireEvent.pointerCancel(row('far.txt'), { pointerType: 'touch', pointerId: 1 })],
  ])('%s is not a long press', async (_, end) => {
    await show();
    down('far.txt');
    await hold(200);
    end();
    await hold(1000);
    expect(menu()).toBeNull();
  });

  it('holding the mouse button down on a result is not a long press', async () => {
    await show();
    down('far.txt', 'mouse');
    await hold(1000);
    expect(menu()).toBeNull();
  });

  it.each([
    ['MacIntel', '⌘↵'],
    ['Linux x86_64', 'Ctrl+↵'],
  ])('spells the show in folder key the same in the footer and the menu on %s', async (platform, keys) => {
    vi.stubGlobal('navigator', { ...navigator, platform });
    await show();
    expect(document.querySelector('.pal-foot .keys')).toHaveTextContent(`${keys} show in folder`);
    rightClick('note.txt');
    expect(item('Show in folder').querySelector('small')).toHaveTextContent(keys);
  });

  it('leaves the list as it is under an open menu while indexing, and catches up after', async () => {
    let indexing = true;
    const answer = respond;
    respond = (url) =>
      url.pathname === '/__serv/api/search' ? { results, truncated: false, indexing, filters: [] } : answer(url);
    await show();
    rightClick('far.txt');
    const target = row('far.txt');
    results = [hit(note)];
    indexing = false;
    await vi.advanceTimersByTimeAsync(RETRY_MS);
    await settle();
    expect(menu()).toHaveAccessibleName('Actions for far.txt');
    expect(row('far.txt')).toBe(target);
    expect(target).toHaveAttribute('aria-selected', 'true');
    press('Escape');
    await vi.advanceTimersByTimeAsync(RETRY_MS);
    await settle();
    expect(within(screen.getByRole('listbox', { name: 'Results' })).getAllByRole('option')).toHaveLength(1);
  });

  it('holds an indexing refresh while a finger is down, so the long press lasts', async () => {
    const answer = respond;
    respond = (url) =>
      url.pathname === '/__serv/api/search' ? { results, truncated: false, indexing: true, filters: [] } : answer(url);
    await show();
    const target = row('far.txt');
    // The retry falls due in the middle of the press.
    await hold(RETRY_MS - 100);
    down('far.txt');
    results = [hit(note)];
    await hold(100);
    await settle();
    expect(row('far.txt')).toBe(target);
    await hold(400);
    expect(menu()).toHaveAccessibleName('Actions for far.txt');
  });

  it.each(['pointerUp', 'pointerCancel'] as const)('refreshes again after a %s', async (end) => {
    const answer = respond;
    respond = (url) =>
      url.pathname === '/__serv/api/search' ? { results, truncated: false, indexing: true, filters: [] } : answer(url);
    await show();
    down('far.txt');
    results = [hit(note)];
    await hold(100);
    fireEvent[end](row('far.txt'), { pointerType: 'touch', pointerId: 1 });
    await hold(RETRY_MS);
    await settle();
    expect(within(screen.getByRole('listbox', { name: 'Results' })).getAllByRole('option')).toHaveLength(1);
  });
});

describe('search with several served folders', () => {
  it('links a result in another root with the root name', async () => {
    history.replaceState(null, '', '/Videos/');
    syncRoute();
    respond = () => ({ results: [res('/Photos/trip/tram.mp4')], truncated: false, indexing: false, filters: [] });
    render(() => <SearchPalette />);
    await openAndSearch('tram');
    expect(screen.getByRole('option').querySelector('small')!.textContent).toBe('Photos/trip');
    press('Enter');
    expect(path()).toBe('/Photos/trip/tram.mp4');
    expect(mode()).toBe('view');
    await openAndSearch('tram');
    press('Enter', { ctrlKey: true, metaKey: true });
    expect(location.pathname + location.hash).toBe('/Photos/trip/#tram.mp4');
  });
});
