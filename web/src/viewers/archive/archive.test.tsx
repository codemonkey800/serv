import { fireEvent, render } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ZipEntry, ZipListing } from '../../api/types';
import { parseLocation, startRouter, viewUrl } from '../../app/router';
import { fakeLayout, go, settle } from '../../browser/testutil';
import { dismissToast, toastItems } from '../../lib/toast';
import { synthEntry } from '../../viewer/kind';
import type { ViewerAction, ViewerProps } from '../types';
import ArchiveViewer from '.';
import { archiveCrumbs, archiveDownloadUrl, entryHref, firstImage, prefixOf, totals } from './archive';

const dir = (entry: string): ZipEntry => ({
  name: entry.replace(/\/$/, '').split('/').pop() ?? '',
  entry,
  isDir: true,
  size: 0,
  compressedSize: 0,
  mtime: 0,
  kind: 'directory',
});
const file = (entry: string, kind: ZipEntry['kind'] = 'text', size = 100): ZipEntry => ({
  name: entry.split('/').pop() ?? '',
  entry,
  isDir: false,
  size,
  compressedSize: Math.floor(size / 2),
  mtime: 1_700_000_000_000,
  kind,
});

/** zip/list stub: listings keyed by prefix; a missing key answers 404 like the server. */
function server(tree: Record<string, ZipEntry[]>) {
  const calls: { path: string | null; prefix: string | null }[] = [];
  const fn = vi.fn(async (input: RequestInfo | URL) => {
    const u = new URL(String(input), 'http://x');
    if (u.pathname !== '/__serv/api/zip/list') return new Response('nope', { status: 404 });
    const prefix = u.searchParams.get('prefix') ?? '';
    calls.push({ path: u.searchParams.get('path'), prefix: u.searchParams.get('prefix') });
    const entries = tree[prefix];
    if (!entries)
      return new Response(JSON.stringify({ error: 'not_found', message: 'not found' }), {
        status: 404,
        headers: { 'Content-Type': 'application/json' },
      });
    const body: ZipListing = { prefix, entries };
    return new Response(JSON.stringify(body), { headers: { 'Content-Type': 'application/json' } });
  });
  vi.stubGlobal('fetch', fn);
  return { fetch: fn, calls };
}

const TREE: Record<string, ZipEntry[]> = {
  '': [dir('docs/'), file('README.md', 'markdown', 2048), file('photo.jpg', 'image', 4096)],
  'docs/': [dir('docs/deep dir/'), file('docs/a b.txt'), file('docs/ünï €.md', 'markdown')],
  'docs/deep dir/': [file('docs/deep dir/x.txt')],
};

function props(archive: string, over: Partial<ViewerProps> = {}): ViewerProps {
  const e = { ...synthEntry(archive), kind: 'archive' as const };
  return { entry: e, src: archive, siblings: [e], onEnded() {}, setActions() {}, ...over };
}

async function open(url: string, archive: string, tree = TREE, over: Partial<ViewerProps> = {}) {
  const s = server(tree);
  go(url);
  const r = render(() => <ArchiveViewer {...props(archive, over)} />);
  await settle();
  return { ...r, ...s };
}

const names = (c: HTMLElement) => [...c.querySelectorAll('.arows .nm span')].map((n) => n.textContent);
const crumbs = (c: HTMLElement) => [...c.querySelectorAll('[data-crumb]')].map((a) => a.textContent);
const here = () => location.pathname + location.search;

let stopRouter: () => void;
let unlayout: () => void;
beforeEach(() => {
  stopRouter = startRouter();
  unlayout = fakeLayout();
  for (const t of toastItems()) dismissToast(t.id);
});
afterEach(() => {
  stopRouter();
  unlayout();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('archive helpers', () => {
  it('takes the prefix from an entry param ending in /', () => {
    expect(prefixOf(null)).toBe('');
    expect(prefixOf('docs/')).toBe('docs/');
    expect(prefixOf('docs/deep dir/')).toBe('docs/deep dir/');
    expect(prefixOf('docs/a.txt')).toBe('');
  });

  it('builds breadcrumbs from the archive name and each prefix folder', () => {
    expect(archiveCrumbs('/z/a.zip', '')).toEqual([{ name: 'a.zip', href: '/z/a.zip?view', current: true }]);
    expect(archiveCrumbs('/z/a.zip', 'docs/deep dir/')).toEqual([
      { name: 'a.zip', href: '/z/a.zip?view', current: false },
      { name: 'docs', href: '/z/a.zip?view&entry=docs%2F', current: false },
      { name: 'deep dir', href: '/z/a.zip?view&entry=docs%2Fdeep%20dir%2F', current: true },
    ]);
  });

  it('encodes spaces and unicode in both the archive path and the entry, and round-trips', () => {
    const archive = '/my files/äøü 漫画.cbz';
    for (const z of [file('docs/a b.txt'), file('docs/ünï €.md'), file('p+q&r=s#t?.txt'), dir('deep dir/')]) {
      const href = entryHref(archive, z);
      expect(href).not.toMatch(/[ #]|[^\x00-\x7f]/);
      const u = new URL(href, 'http://x');
      const r = parseLocation(u.pathname, u.search, u.hash);
      expect(r).toMatchObject({ path: archive, mode: 'view', entry: z.entry });
    }
    expect(entryHref(archive, file('docs/a b.txt'))).toBe(
      '/my%20files/%C3%A4%C3%B8%C3%BC%20%E6%BC%AB%E7%94%BB.cbz?view&entry=docs%2Fa%20b.txt',
    );
    expect(archiveDownloadUrl('/my files/a b.zip')).toBe('/my%20files/a%20b.zip?download');
  });

  it('sends a folder click to its prefix and a file click to its exact entry', () => {
    expect(entryHref('/a.zip', dir('docs/'))).toBe('/a.zip?view&entry=docs%2F');
    expect(entryHref('/a.zip', file('docs/x.txt'))).toBe('/a.zip?view&entry=docs%2Fx.txt');
  });

  it('totals files and bytes, not folders', () => {
    expect(totals(TREE[''])).toEqual({ files: 2, folders: 1, size: 6144, packed: 3072 });
  });

  it('finds the first image depth-first, and gives up with none', async () => {
    const tree: Record<string, ZipEntry[]> = {
      '': [dir('a/'), dir('b/'), file('info.txt')],
      'a/': [file('a/notes.txt')],
      'b/': [dir('b/c/'), file('b/02.png', 'image')],
      'b/c/': [file('b/c/01.png', 'image')],
    };
    const list = async (p: string) => tree[p] ?? [];
    expect((await firstImage('/c.cbz', '', list))?.entry).toBe('b/02.png');
    expect(await firstImage('/c.cbz', '', async () => [file('x.txt')])).toBeNull();
  });
});

describe('archive viewer', () => {
  it('lists the root level with size, packed size and mtime, folders marked', async () => {
    const { container, calls } = await open('/z/a.zip?view', '/z/a.zip');
    expect(calls).toEqual([{ path: '/z/a.zip', prefix: null }]);
    expect(names(container)).toEqual(['docs/', 'README.md', 'photo.jpg']);
    const readme = container.querySelector('[data-entry="README.md"]') as HTMLElement;
    const cells = [...readme.querySelectorAll('.r')].map((c) => c.textContent);
    expect(cells[0]).toBe('2.0 KB');
    expect(cells[1]).toBe('1.0 KB');
    expect(cells[2]).not.toBe('—');
    const docs = container.querySelector('[data-entry="docs/"]') as HTMLElement;
    expect([...docs.querySelectorAll('.r')].map((c) => c.textContent)).toEqual(['—', '—', '—']);
    expect(container.querySelector('[data-meta]')).toHaveTextContent('1 folder · 2 files · 6.0 KB unpacked · 3.0 KB packed');
    expect(crumbs(container)).toEqual(['a.zip']);
    expect(container.querySelector('.chip')).toHaveTextContent('ZIP');
  });

  it('lists the root for an empty entry param, the same as no entry', async () => {
    const { container, calls } = await open('/z/a.zip?view&entry=', '/z/a.zip');
    expect(container.querySelector('[data-viewer=fallback]')).toBeNull();
    expect(calls.map((c) => c.path)).toEqual(['/z/a.zip']);
    expect(names(container)).toEqual(['docs/', 'README.md', 'photo.jpg']);
    expect(crumbs(container)).toEqual(['a.zip']);
  });

  it('navigates into a folder by prefix, with breadcrumbs back out', async () => {
    const { container, calls } = await open('/z/a.zip?view', '/z/a.zip');
    const docs = container.querySelector('[data-entry="docs/"] a.nm') as HTMLAnchorElement;
    expect(docs.getAttribute('href')).toBe('/z/a.zip?view&entry=docs%2F');
    fireEvent.click(docs);
    await settle();
    expect(here()).toBe('/z/a.zip?view&entry=docs%2F');
    expect(calls.at(-1)).toEqual({ path: '/z/a.zip', prefix: 'docs/' });
    expect(names(container)).toEqual(['deep dir/', 'a b.txt', 'ünï €.md']);
    expect(crumbs(container)).toEqual(['a.zip', 'docs']);

    fireEvent.click(container.querySelector('[data-entry="docs/deep dir/"] a.nm') as HTMLElement);
    await settle();
    expect(calls.at(-1)).toEqual({ path: '/z/a.zip', prefix: 'docs/deep dir/' });
    expect(names(container)).toEqual(['x.txt']);
    expect(crumbs(container)).toEqual(['a.zip', 'docs', 'deep dir']);
    expect(container.querySelector('[data-crumb][aria-current=page]')).toHaveTextContent('deep dir');

    // Up two levels through the first crumb.
    fireEvent.click(container.querySelectorAll('[data-crumb]')[0]);
    await settle();
    expect(here()).toBe('/z/a.zip?view');
    expect(names(container)).toEqual(['docs/', 'README.md', 'photo.jpg']);
  });

  it('opens a file at its exact entry URL, and offers entry and archive downloads', async () => {
    const { container } = await open('/my files/a b.zip?view&entry=docs%2F', '/my files/a b.zip');
    const row = container.querySelector('[data-entry="docs/ünï €.md"]') as HTMLElement;
    const link = row.querySelector('a.nm') as HTMLAnchorElement;
    expect(link.getAttribute('href')).toBe(viewUrl('/my files/a b.zip', 'docs/ünï €.md'));
    const dl = row.querySelector('[data-action=download-entry]') as HTMLAnchorElement;
    expect(dl.getAttribute('href')).toBe(
      '/__serv/zip/entry?path=/my%20files/a%20b.zip&entry=docs%2F%C3%BCn%C3%AF%20%E2%82%AC.md',
    );
    expect(dl).toHaveAttribute('download', 'ünï €.md');
    expect(container.querySelector('[data-entry="docs/deep dir/"] [data-action=download-entry]')).toBeNull();
    const all = container.querySelector('[data-action=download-archive]') as HTMLAnchorElement;
    expect(all.getAttribute('href')).toBe('/my%20files/a%20b.zip?download');
    expect(all).toHaveTextContent('Download .zip');

    fireEvent.click(link);
    flush();
    expect(parseLocation(location.pathname, location.search, '')).toMatchObject({
      path: '/my files/a b.zip',
      mode: 'view',
      entry: 'docs/ünï €.md',
    });
  });

  it('shows "No such entry" for an unknown prefix, with a way back', async () => {
    const { container } = await open('/z/a.zip?view&entry=nope%2F', '/z/a.zip');
    const st = container.querySelector('[data-state=missing]') as HTMLElement;
    expect(st).not.toBeNull();
    expect(st.querySelector('h2')).toHaveTextContent('No such entry');
    expect(st).toHaveTextContent('nope/');
    expect(st.querySelector('a')?.getAttribute('href')).toBe('/z/a.zip?view');
    expect(container.querySelector('.arows')).toBeNull();
  });

  it('shows an unsupported archive and an empty folder', async () => {
    const s = vi.fn(async () =>
      new Response(JSON.stringify({ error: 'unsupported', message: 'encrypted archive' }), { status: 415 }),
    );
    vi.stubGlobal('fetch', s);
    go('/z/enc.zip?view');
    const r = render(() => <ArchiveViewer {...props('/z/enc.zip')} />);
    await settle();
    expect(r.container.querySelector('[data-state=error] h2')).toHaveTextContent("This archive can't be opened");
    expect(r.container).toHaveTextContent('encrypted archive');
    r.unmount();

    const { container } = await open('/z/a.zip?view&entry=e%2F', '/z/a.zip', { 'e/': [] });
    expect(container.querySelector('.aempty')).toHaveTextContent('This folder is empty.');
  });

  it('renders only the visible rows of a huge level', async () => {
    const many = Array.from({ length: 10_000 }, (_, i) => file(`f${String(i).padStart(5, '0')}.txt`));
    const { container } = await open('/z/big.zip?view', '/z/big.zip', { '': many });
    const n = container.querySelectorAll('.arows .ar').length;
    expect(n).toBeGreaterThan(5);
    expect(n).toBeLessThan(80);
    expect(container.querySelector('[data-meta]')).toHaveTextContent('10000 files');
  });

  it('adds "Read as comic" for .cbz only, opening the first image entry', async () => {
    let acts: ViewerAction[] = [];
    const tree: Record<string, ZipEntry[]> = {
      '': [dir('pages/'), file('info.txt')],
      'pages/': [file('pages/001 é.jpg', 'image'), file('pages/002.jpg', 'image')],
    };
    await open('/c/My Comic.cbz?view', '/c/My Comic.cbz', tree, { setActions: (a) => (acts = a) });
    expect(acts.map((a) => a.id)).toEqual(['read-comic']);
    expect(acts[0].label).toBe('Read as comic');
    acts[0].run();
    await settle();
    expect(here()).toBe(viewUrl('/c/My Comic.cbz', 'pages/001 é.jpg'));

    acts = [{ id: 'x', label: 'x', run() {} }];
    await open('/z/a.zip?view', '/z/a.zip', TREE, { setActions: (a) => (acts = a) });
    expect(acts).toEqual([]);
  });

  it('tells the user when a comic has no images', async () => {
    let acts: ViewerAction[] = [];
    await open('/c/empty.cbz?view', '/c/empty.cbz', { '': [file('a.txt')] }, { setActions: (a) => (acts = a) });
    acts[0].run();
    await settle();
    expect(toastItems().map((t) => t.message)).toContain('No images in this archive');
    expect(here()).toBe('/c/empty.cbz?view');
  });

  it('falls back for an archive opened as an entry of another archive', async () => {
    const { container, fetch } = await open('/z/a.zip?view&entry=inner.zip', '/z/a.zip');
    expect(container.querySelector('[data-viewer=fallback]')).toHaveTextContent("Archives inside archives can't be listed");
    expect(fetch).not.toHaveBeenCalled();
  });
});
