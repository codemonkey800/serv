// Shared fixtures for the browser tests.
import { flush } from 'solid-js';
import { vi } from 'vitest';
import { listings } from '../api/cache';
import { resetInfo } from '../api/info';
import type { Entry, EntryKind, Info, Listing, Op, SizeResponse } from '../api/types';
import { syncRoute } from '../app/router';
import { resetSaveSupport } from '../save/photos';
import { resetBatchActions } from './batch';
import { resetEntryActions } from './entry';
import { closeMenu } from './menu';
import { resetOrder, setDefaultSortForTest } from './order';
import { resetReadme } from './readme';
import { resetSelection } from './selection';
import { resetThumbFailures, sizes } from './sizes';

export const INFO: Info = {
  version: '1',
  rootName: 'r',
  writable: false,
  can: ['read'],
  auth: false,
  user: null,
  signIn: null,
  tls: false,
  liveReload: false,
  thumbs: true,
  readme: true,
  ffmpeg: true,
  lanUrls: [],
  maxUpload: null,
  maxEdit: 1048576,
  trashExpiry: null,
  uploadExpiry: 86400,
  file: null,
};

/** The info of a server with several folders, whose `/` only lists them. */
export const MULTI_INFO: Info = { ...INFO, rootName: 'serv', multiRoot: true };

export function entry(dir: string, name: string, kind: EntryKind = 'text', over: Partial<Entry> = {}): Entry {
  const isDir = kind === 'directory';
  return {
    name,
    path: dir + name + (isDir ? '/' : ''),
    kind,
    mime: 'application/octet-stream',
    size: 0,
    mtime: 0,
    isDir,
    isSymlink: false,
    hidden: name.startsWith('.'),
    ...over,
  };
}

export function listing(path: string, entries: Entry[], can: Op[] = ['read']): Listing {
  const t = path.slice(0, -1);
  return {
    path,
    parent: path === '/' ? null : t.slice(0, t.lastIndexOf('/') + 1) || '/',
    can,
    writable: can.some((o) => o !== 'read'),
    entries,
  };
}

export interface Routes {
  info?: Info;
  /** Folder path to listing (hidden off) or a status code. */
  lists?: Record<string, Listing | number>;
  /** Folder path to listing with hidden=1. */
  hiddenLists?: Record<string, Listing | number>;
  /** Raw file path to its body, or a status code. Served for paths outside `/__serv/`. */
  files?: Record<string, string | number>;
  size?: (path: string, signal: AbortSignal | undefined) => Promise<SizeResponse> | SizeResponse;
}

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

const CODE: Record<number, string> = { 400: 'bad_request', 401: 'unauthorized', 403: 'forbidden', 404: 'not_found', 500: 'internal' };

/** Stubs fetch with the serv routes the browser calls. Returns the mock. */
export function stubServer(r: Routes) {
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const u = new URL(String(input), 'http://x');
    const p = decodeURIComponent(u.searchParams.get('path') ?? '/');
    if (u.pathname === '/__serv/api/info') return json(r.info ?? INFO);
    if (u.pathname === '/__serv/api/list') {
      const table = u.searchParams.get('hidden') === '1' ? (r.hiddenLists ?? r.lists) : r.lists;
      const v = table?.[p];
      if (v === undefined) return json({ error: 'not_found', message: 'not found' }, 404);
      if (typeof v === 'number') return json({ error: CODE[v] ?? 'unknown', message: `status ${v}` }, v);
      return json(v);
    }
    if (u.pathname === '/__serv/api/size') {
      if (!r.size) return json({ bytes: 0, files: 0, partial: false });
      return json(await r.size(p, init?.signal ?? undefined));
    }
    if (!u.pathname.startsWith('/__serv/') && r.files) {
      const v = r.files[decodeURIComponent(u.pathname)];
      if (typeof v === 'string') return new Response(v, { headers: { 'Content-Type': 'text/plain' } });
      if (typeof v === 'number') return new Response('', { status: v });
    }
    return json({ error: 'not_found', message: 'not found' }, 404);
  });
  vi.stubGlobal('fetch', fn);
  return fn;
}

/** Makes this a phone whose browser can share files, which Save to Photos asks for. */
export function stubSaveSupport() {
  vi.stubGlobal('isSecureContext', true);
  vi.stubGlobal('matchMedia', (q: string) => ({
    matches: q === '(pointer: coarse)',
    addEventListener() {},
    removeEventListener() {},
  }));
  vi.stubGlobal('navigator', { ...navigator, share: vi.fn(async () => {}), canShare: () => true });
  resetSaveSupport();
}

/** Gives every element a layout size, since jsdom has none. The views read clientWidth/Height. */
export function fakeLayout(width = 1024, height = 720) {
  const w = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(width);
  const h = vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(height);
  return () => {
    w.mockRestore();
    h.mockRestore();
  };
}

export function go(url: string) {
  history.replaceState(null, '', url);
  syncRoute();
  flush();
}

export function resetAll() {
  localStorage.clear();
  listings.clear();
  resetInfo();
  setDefaultSortForTest(null);
  resetOrder();
  resetReadme();
  resetSelection();
  resetBatchActions();
  resetEntryActions();
  closeMenu();
  resetThumbFailures();
  sizes.clear();
}

/** Lets fetch promises and the microtasks after them run, then flushes Solid. */
export async function settle(times = 6) {
  for (let i = 0; i < times; i++) {
    await new Promise((r) => setTimeout(r, 0));
    flush();
  }
}

export function press(key: string, init: KeyboardEventInit = {}) {
  window.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init }));
  flush();
}
