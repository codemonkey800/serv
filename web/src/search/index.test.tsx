import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SearchResponse, SearchResult } from '../api/types';
import { path, syncRoute } from '../app/router';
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
  return { path: p, name, kind: isDir ? 'directory' : 'video', isDir, score: 1, indices };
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
  respond = () => ({ results: [], truncated: false, indexing: false });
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
        release = () => r({ results: [res('/photos/old.mp4')], truncated: false, indexing: false });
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
        ? { results: [], truncated: false, indexing: true }
        : { results: [res('/photos/a.mp4', [8])], truncated: false, indexing: false };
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
    respond = () => ({ results: [], truncated: false, indexing: true });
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
    respond = () => ({ results: [res('/photos/2024/deep/f#1.mp4')], truncated: false, indexing: false });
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
