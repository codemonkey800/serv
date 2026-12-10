import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { listings } from '../api/cache';
import type { Entry, Op } from '../api/types';
import { Browser } from '../browser';
import { selection } from '../browser/selection';
import { entry, fakeLayout, go, INFO, listing, press, resetAll, settle, stubServer } from '../browser/testutil';
import { ToastHost } from '../lib/toast';
import { WriteLayer } from '.';

const D = '/d/';
const ALL: Op[] = ['read', 'upload', 'mkdir', 'rename', 'delete'];
let restoreLayout: () => void;
beforeEach(() => {
  resetAll();
  restoreLayout = fakeLayout();
});
afterEach(() => {
  restoreLayout();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

interface Call {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: Record<string, unknown>;
}

/** A fake server with a few folders. `/fs/move` edits them; `fail` makes the next write answer with an error. */
function world(
  init: Record<string, Entry[]>,
  opts: { can?: Record<string, Op[]>; defaultCan?: Op[] } = {},
) {
  const dirs: Record<string, Entry[]> = Object.fromEntries(Object.entries(init).map(([k, v]) => [k, [...v]]));
  const state = { fail: null as null | { status: number; error: string; message: string } };
  const lists: Parameters<typeof stubServer>[0]['lists'] = {};
  const sync = () => {
    for (const d of Object.keys(dirs)) lists[d] = listing(d, dirs[d], opts.can?.[d] ?? opts.defaultCan ?? ALL);
  };
  sync();
  const base = stubServer({ info: { ...INFO, writable: true }, lists });
  const writes: Call[] = [];
  const json = (b: unknown, status = 200) =>
    new Response(JSON.stringify(b), { status, headers: { 'Content-Type': 'application/json' } });
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (!url.startsWith('/__serv/api/fs/')) {
      sync();
      return base(input, init);
    }
    const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
    writes.push({ url, method: init?.method ?? 'GET', headers: { ...(init?.headers as Record<string, string>) }, body });
    if (state.fail) {
      const f = state.fail;
      state.fail = null;
      return json({ error: f.error, message: f.message }, f.status);
    }
    if (url.endsWith('/move')) {
      const path = decodeURIComponent(String(body.path));
      const dest = decodeURIComponent(String(body.dest));
      const src = Object.keys(dirs).find((d) => dirs[d].some((e) => e.path === path))!;
      const old = dirs[src].find((e) => e.path === path)!;
      dirs[src] = dirs[src].filter((e) => e !== old);
      const moved = { ...old, path: dest + old.name + (old.isDir ? '/' : '') };
      dirs[dest] = [...(dirs[dest] ?? []), moved];
      return json(moved);
    }
    return json({ error: 'not_found', message: 'not found' }, 404);
  });
  vi.stubGlobal('fetch', fn);
  return { dirs, state, writes, fn };
}

const tree = (): Record<string, Entry[]> => ({
  '/': [entry('/', 'd', 'directory'), entry('/', 'top', 'directory')],
  '/d/': [
    entry(D, 'a.txt', 'text', { size: 10 }),
    entry(D, 'b.txt', 'text', { size: 20 }),
    entry(D, 'c.txt', 'text', { size: 30 }),
    entry(D, 'sub', 'directory'),
  ],
  '/d/sub/': [entry('/d/sub/', 'inner', 'directory'), entry('/d/sub/', 'x.txt', 'text')],
  '/d/sub/inner/': [],
  '/top/': [],
});

async function mount(opts: Parameters<typeof world>[1] = {}, init: Record<string, Entry[]> = tree()) {
  const w = world(init, opts);
  go(D);
  const r = render(() => (
    <div class="app">
      <Browser />
      <WriteLayer />
      <ToastHost />
    </div>
  ));
  await settle();
  return { ...r, ...w };
}

const toasts = () => [...document.querySelectorAll('.toast')].map((t) => (t.textContent ?? '').replace(/×$/, ''));
const dlg = () => screen.getByRole('dialog', { name: /^Move / });
const moveHere = () => screen.getByRole('button', { name: 'Move here' }) as HTMLButtonElement;
const hint = () => dlg().querySelector('.hint')!;
const folderRow = (name: string) =>
  [...dlg().querySelectorAll<HTMLButtonElement>('.mv-list button:not(.mv-up)')].find((b) => b.textContent === name)!;
const rowNames = () => [...dlg().querySelectorAll('.mv-list button:not(.mv-up)')].map((b) => b.textContent);
const openFromRow = (c: HTMLElement, p: string) => {
  fireEvent.click(c.querySelector(`[data-path="${p}"] [aria-label=Move]`)!);
  flush();
};
async function enter(name: string) {
  fireEvent.click(folderRow(name)!);
  await settle();
}

describe('move dialog', () => {
  it('opens from the row button and starts in the current folder', async () => {
    const { container } = await mount();
    openFromRow(container, '/d/a.txt');
    expect(dlg().getAttribute('aria-modal')).toBe('true');
    expect(screen.getByRole('heading', { name: 'Move “a.txt”' })).toBeInTheDocument();
    expect(dlg().querySelector('.path')!.textContent).toBe('/d/');
    expect(rowNames()).toEqual(['sub']);
    expect(moveHere()).toBeDisabled();
    expect(hint().textContent).toBe("It's already in this folder.");
  });

  it('opens from the right-click menu', async () => {
    const { container } = await mount();
    fireEvent.contextMenu(container.querySelector('[data-path="/d/c.txt"]')!, { clientX: 20, clientY: 30 });
    flush();
    fireEvent.click(screen.getByRole('menuitem', { name: /Move to…/ }));
    flush();
    expect(screen.getByRole('heading', { name: 'Move “c.txt”' })).toBeInTheDocument();
  });

  it('focuses the first row when it opens, and again after each load', async () => {
    const { container } = await mount();
    openFromRow(container, '/d/a.txt');
    await settle();
    expect(document.activeElement).toBe(dlg().querySelector('.mv-up'));
    await enter('sub');
    expect(document.activeElement).toBe(dlg().querySelector('.mv-up'));
  });

  it('moves a file into a subfolder: request, listing, selection and toast', async () => {
    const { container, writes } = await mount();
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    expect(dlg().querySelector('.path')!.textContent).toBe('/d/sub/');
    expect(rowNames()).toEqual(['inner']);
    expect(moveHere()).not.toBeDisabled();

    fireEvent.click(moveHere());
    await settle();
    expect(writes).toHaveLength(1);
    expect(writes[0]).toMatchObject({
      url: '/__serv/api/fs/move',
      method: 'POST',
      headers: { 'X-Serv-Write': '1' },
      body: { path: '/d/a.txt', dest: '/d/sub/' },
    });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(container.querySelector('[data-path="/d/a.txt"]')).toBeNull();
    expect(selection()).toBe('/d/b.txt');
    expect(toasts()).toContain('Moved “a.txt” to /d/sub/');
    expect(listings.get('/d/sub/')).toBeUndefined();
  });

  it('percent-encodes both paths', async () => {
    const init = tree();
    init['/d/'] = [entry(D, 'my file.txt'), entry(D, 'a b', 'directory')];
    init['/d/a b/'] = [];
    const { container, writes } = await mount({}, init);
    openFromRow(container, '/d/my file.txt');
    await enter('a b');
    fireEvent.click(moveHere());
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/my%20file.txt', dest: '/d/a%20b/' });
  });

  it('goes up with the up row, and has none at the root', async () => {
    const { container, writes } = await mount();
    openFromRow(container, '/d/a.txt');
    fireEvent.click(dlg().querySelector('.mv-up')!);
    await settle();
    expect(dlg().querySelector('.path')!.textContent).toBe('/');
    expect(rowNames()).toEqual(['d', 'top']);
    expect(dlg().querySelector('.mv-up')).toBeNull();
    await enter('top');
    expect(moveHere()).not.toBeDisabled();
    fireEvent.click(moveHere());
    await settle();
    expect(writes[0].body.dest).toBe('/top/');
  });

  it('walks the folder rows with the arrow keys', async () => {
    const { container } = await mount();
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    const up = dlg().querySelector<HTMLButtonElement>('.mv-up')!;
    expect(document.activeElement).toBe(up);
    fireEvent.keyDown(up, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(folderRow('inner'));
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(up);
  });

  it("disables a moved folder's own row", async () => {
    const { container } = await mount();
    openFromRow(container, '/d/sub/');
    expect(folderRow('sub')).toBeDisabled();
  });

  it('says so when the folder is empty', async () => {
    const { container } = await mount();
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    await enter('inner');
    expect(dlg().textContent).toContain('No folders here.');
    expect(moveHere()).not.toBeDisabled();
  });

  it('disables Move here on a name clash', async () => {
    const init = tree();
    init['/d/sub/'] = [entry('/d/sub/', 'a.txt', 'text')];
    const { container, writes } = await mount({}, init);
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    expect(moveHere()).toBeDisabled();
    expect(hint().textContent).toBe('An item named “a.txt” already exists here.');
    fireEvent.click(moveHere());
    await settle();
    expect(writes).toHaveLength(0);
  });

  it('disables Move here in a folder without rename', async () => {
    const { container } = await mount({ can: { '/d/sub/': ['read', 'upload'] } });
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    expect(moveHere()).toBeDisabled();
    expect(hint().textContent).toMatch(/isn't allowed/);
  });

  it('shows a load error in the hint and keeps the up row usable', async () => {
    const init = tree();
    delete init['/d/sub/'];
    const { container } = await mount({}, init);
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    expect(hint().classList.contains('err')).toBe(true);
    expect(moveHere()).toBeDisabled();
    fireEvent.click(dlg().querySelector('.mv-up')!);
    await settle();
    expect(dlg().querySelector('.path')!.textContent).toBe('/d/');
    expect(hint().classList.contains('err')).toBe(false);
  });

  it('stays open with the server message when the move is refused', async () => {
    const { container, state, writes } = await mount();
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    state.fail = { status: 409, error: 'conflict', message: 'the destination already has that name' };
    fireEvent.click(moveHere());
    await settle();
    expect(writes).toHaveLength(1);
    expect(dlg()).toBeInTheDocument();
    expect(hint().textContent).toContain('the destination already has that name');
    expect(hint().classList.contains('err')).toBe(true);
    expect(toasts()).toContain('the destination already has that name');
    expect(container.querySelector('[data-path="/d/a.txt"]')).not.toBeNull();
    // Opening another folder clears it.
    fireEvent.click(dlg().querySelector('.mv-up')!);
    await settle();
    expect(hint().classList.contains('err')).toBe(false);
  });

  it('closes with Escape and Cancel without moving', async () => {
    const { container, writes } = await mount();
    openFromRow(container, '/d/a.txt');
    press('Escape');
    expect(screen.queryByRole('dialog')).toBeNull();
    openFromRow(container, '/d/a.txt');
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(writes).toHaveLength(0);
  });
});

describe('move gating', () => {
  it('offers Move only with rename', async () => {
    const a = await mount({ defaultCan: ['read', 'delete'] });
    expect(a.container.querySelector('[data-path="/d/b.txt"] [aria-label=Move]')).toBeNull();
    fireEvent.contextMenu(a.container.querySelector('[data-path="/d/b.txt"]')!, { clientX: 5, clientY: 5 });
    flush();
    expect(screen.queryByRole('menuitem', { name: /Move to/ })).toBeNull();
    a.unmount();
    document.body.innerHTML = '';
    listings.clear();

    const b = await mount({ defaultCan: ['read', 'rename'] });
    expect(b.container.querySelector('[data-path="/d/b.txt"] [aria-label=Move]')).not.toBeNull();
    fireEvent.contextMenu(b.container.querySelector('[data-path="/d/b.txt"]')!, { clientX: 5, clientY: 5 });
    flush();
    expect(screen.getByRole('menuitem', { name: /Move to/ })).toBeInTheDocument();
  });
});

describe('move and the listing cache', () => {
  it('drops the source and destination listings for a file, and keeps the rest', async () => {
    const { container } = await mount();
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    expect(listings.get('/d/sub/')).toBeDefined();
    // Another folder cached on the way, and untouched by moving a file.
    fireEvent.click(dlg().querySelector('.mv-up')!);
    await settle();
    fireEvent.click(dlg().querySelector('.mv-up')!);
    await settle();
    expect(listings.get('/')).toBeDefined();
    await enter('top');
    fireEvent.click(moveHere());
    await settle();
    // `/d/` was refreshed after the move, so it is cached again; the destination is not.
    expect(listings.get('/top/')).toBeUndefined();
    expect(listings.get('/d/sub/')).toBeDefined();
    expect(listings.get('/')).toBeDefined();
  });

  it('drops every listing when a folder moves', async () => {
    const { container } = await mount();
    openFromRow(container, '/d/sub/');
    fireEvent.click(dlg().querySelector('.mv-up')!);
    await settle();
    expect(listings.get('/')).toBeDefined();
    await enter('top');
    fireEvent.click(moveHere());
    await settle();
    expect(listings.get('/')).toBeUndefined();
    expect(listings.get('/top/')).toBeUndefined();
  });
});
