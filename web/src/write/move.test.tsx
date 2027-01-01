import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { listings } from '../api/cache';
import type { Entry, Info, Op } from '../api/types';
import { Browser } from '../browser';
import { setView } from '../browser/order';
import { select, selection, setPicked } from '../browser/selection';
import { sizes } from '../browser/sizes';
import { entry, fakeLayout, go, INFO, listing, MULTI_INFO, press, resetAll, settle, stubServer } from '../browser/testutil';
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
  opts: { can?: Record<string, Op[]>; defaultCan?: Op[]; info?: Info } = {},
) {
  const dirs: Record<string, Entry[]> = Object.fromEntries(Object.entries(init).map(([k, v]) => [k, [...v]]));
  const state = {
    fail: null as null | { status: number; error: string; message: string },
    /** How many listing requests each folder has had. */
    listed: {} as Record<string, number>,
    /** While set, a move waits for it before it answers. */
    gate: null as null | Promise<void>,
  };
  const lists: Parameters<typeof stubServer>[0]['lists'] = {};
  const sync = () => {
    for (const d of Object.keys(dirs)) lists[d] = listing(d, dirs[d], opts.can?.[d] ?? opts.defaultCan ?? ALL);
  };
  sync();
  const base = stubServer({ info: { ...(opts.info ?? INFO), writable: true }, lists });
  const writes: Call[] = [];
  const json = (b: unknown, status = 200) =>
    new Response(JSON.stringify(b), { status, headers: { 'Content-Type': 'application/json' } });
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (!url.startsWith('/__serv/api/fs/')) {
      sync();
      const u = new URL(url, 'http://x');
      const at = decodeURIComponent(u.searchParams.get('path') ?? '');
      if (u.pathname === '/__serv/api/list') state.listed[at] = (state.listed[at] ?? 0) + 1;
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
      await state.gate;
      const path = decodeURIComponent(String(body.path));
      const dest = decodeURIComponent(String(body.dest));
      const src = Object.keys(dirs).find((d) => dirs[d].some((e) => e.path === path))!;
      const old = dirs[src].find((e) => e.path === path)!;
      if (dirs[dest]?.some((e) => e.name === old.name))
        return json({ error: 'conflict', message: 'that name is already taken' }, 409);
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

async function mount(opts: Parameters<typeof world>[1] = {}, init: Record<string, Entry[]> = tree(), at = D) {
  const w = world(init, opts);
  go(at);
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
  fireEvent.click(c.querySelector(`[data-path="${p}"] .more`)!);
  flush();
  fireEvent.click(screen.getByRole('menuitem', { name: /Move to/ }));
  flush();
};
/** The browser's own read actions, which entry-actions.test covers. */
const READ_ITEMS = [
  'Open in new tab',
  'Open raw file',
  'Download',
  'Copy download command',
  'Copy link',
  'Copy path',
  'Share…',
  'Checksum',
  'Details',
];
/** The other labels in the menu a right-click on the entry opens. Leaves it closed. */
const menuOf = (c: HTMLElement, p: string) => {
  fireEvent.contextMenu(c.querySelector(`[data-path="${p}"]`)!, { clientX: 5, clientY: 5 });
  flush();
  const items = screen
    .getAllByRole('menuitem')
    .map((m) => m.querySelector('.mi-l')!.textContent!)
    .filter((t) => !READ_ITEMS.includes(t));
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  flush();
  return items;
};
async function enter(name: string) {
  fireEvent.click(folderRow(name)!);
  await settle();
}

describe('move dialog', () => {
  it('opens from the ⋯ menu and starts in the current folder', async () => {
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

  it('disables Move here in a folder without rename or upload', async () => {
    const { container } = await mount({ can: { '/d/sub/': ['read'] } });
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    expect(moveHere()).toBeDisabled();
    expect(hint().textContent).toMatch(/isn't allowed/);
  });

  it('allows a file to move into a folder with upload and no rename', async () => {
    const { container, writes } = await mount({ can: { '/d/sub/': ['read', 'upload'] } });
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    expect(moveHere()).not.toBeDisabled();
    fireEvent.click(moveHere());
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/a.txt', dest: '/d/sub/' });
  });

  it('blocks a folder move into a destination with upload but no mkdir or rename', async () => {
    const { container } = await mount({ can: { '/top/': ['read', 'upload'] } });
    openFromRow(container, '/d/sub/');
    fireEvent.click(dlg().querySelector('.mv-up')!);
    await settle();
    await enter('top');
    expect(moveHere()).toBeDisabled();
    expect(hint().textContent).toMatch(/isn't allowed/);
  });

  it('shows the server refusal when the visible grants allow a move', async () => {
    const { container, state } = await mount({ can: { [D]: ['read', 'delete'], '/d/sub/': ['read', 'upload'] } });
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    state.fail = { status: 403, error: 'forbidden', message: 'rename is required within the same rule' };
    fireEvent.click(moveHere());
    await settle();
    expect(dlg()).toBeInTheDocument();
    expect(hint().textContent).toBe('rename is required within the same rule');
    expect(toasts()).toContain('rename is required within the same rule');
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

  it('ignores navigation and disables the rows while a move is in flight', async () => {
    const { container, state, writes } = await mount();
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    let release!: () => void;
    state.gate = new Promise<void>((r) => (release = r));
    fireEvent.click(moveHere());
    flush();
    expect(writes).toHaveLength(1);
    expect(folderRow('inner')).toBeDisabled();
    expect(dlg().querySelector<HTMLButtonElement>('.mv-up')).toBeDisabled();
    fireEvent.click(folderRow('inner'));
    fireEvent.click(dlg().querySelector('.mv-up')!);
    await settle();
    expect(dlg().querySelector('.path')!.textContent).toBe('/d/sub/');
    release();
    await settle();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(writes).toHaveLength(1);
  });

  it('re-enables the rows when the move is refused', async () => {
    const { container, state } = await mount();
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    state.fail = { status: 409, error: 'conflict', message: 'the destination already has that name' };
    fireEvent.click(moveHere());
    await settle();
    expect(folderRow('inner')).not.toBeDisabled();
    expect(dlg().querySelector<HTMLButtonElement>('.mv-up')).not.toBeDisabled();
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
  it('offers Move with read and delete and no rename', async () => {
    const { container } = await mount({ defaultCan: ['read', 'delete'] });
    expect(menuOf(container, '/d/b.txt')).toEqual(['Open', 'Move to…', 'Copy to…', 'Delete']);
    openFromRow(container, '/d/b.txt');
    expect(dlg()).toBeInTheDocument();
  });

  it('offers the Move shortcut with read and delete and no rename', async () => {
    await mount({ defaultCan: ['read', 'delete'] });
    select(D, '/d/b.txt');
    flush();
    fireEvent.keyDown(document.body, { key: 'M', shiftKey: true });
    flush();
    expect(dlg()).toHaveAccessibleName('Move b.txt');
  });

  it('does not offer Move with delete alone', async () => {
    const a = await mount({ defaultCan: ['delete'] });
    expect(menuOf(a.container, '/d/b.txt')).toEqual(['Delete']);
    select(D, '/d/b.txt');
    flush();
    fireEvent.keyDown(document.body, { key: 'M', shiftKey: true });
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('offers Move with rename', async () => {
    const b = await mount({ defaultCan: ['read', 'rename'] });
    expect(menuOf(b.container, '/d/b.txt')).toEqual(['Open', 'Rename', 'Move to…', 'Copy to…']);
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

  it("forgets the folder sizes of both sides and their ancestors", async () => {
    const forget = vi.spyOn(sizes, 'forget');
    const { container } = await mount();
    openFromRow(container, '/d/a.txt');
    await enter('sub');
    fireEvent.click(moveHere());
    await settle();
    expect(forget).toHaveBeenCalledTimes(1);
    const paths = [...forget.mock.calls[0][0]].sort();
    expect(paths).toEqual(['/', '/d/', '/d/sub/']);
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

describe('drag a row or tile onto a folder', () => {
  const MOVE = 'application/x-serv-move';
  /** A drag event with a fake `dataTransfer`: `types` lists what the drag carries. */
  function drag(type: string, types: string[] = [MOVE]) {
    const ev = new Event(type, { bubbles: true, cancelable: true }) as DragEvent;
    const store: Record<string, string> = {};
    const dt = {
      types,
      items: [],
      files: [],
      dropEffect: 'none',
      effectAllowed: 'uninitialized',
      setData: vi.fn((t: string, v: string) => {
        store[t] = v;
      }),
      getData: (t: string) => store[t] ?? '',
    };
    Object.defineProperty(ev, 'dataTransfer', { value: dt });
    return Object.assign(ev, { dt });
  }
  const at = (c: HTMLElement, p: string) => c.querySelector<HTMLElement>(`[data-path="${p}"]`)!;
  const start = (c: HTMLElement, p: string) => {
    const ev = drag('dragstart', []);
    at(c, p).dispatchEvent(ev);
    flush();
    return ev;
  };
  const hover = (c: HTMLElement, p: string, type = 'dragover') => {
    const ev = drag(type);
    at(c, p).dispatchEvent(ev);
    flush();
    return ev;
  };

  it('starts no move from a touch, and still does from a mouse', async () => {
    const { container, writes } = await mount();
    fireEvent.pointerDown(at(container, '/d/a.txt'), { pointerType: 'touch', pointerId: 1 });
    const ev = start(container, '/d/a.txt');
    expect(ev.defaultPrevented).toBe(true);
    expect(ev.dt.setData).not.toHaveBeenCalled();
    expect(hover(container, '/d/sub/').defaultPrevented).toBe(false);
    at(container, '/d/sub/').dispatchEvent(drag('drop'));
    await settle();
    expect(writes).toEqual([]);
    fireEvent.pointerDown(at(container, '/d/a.txt'), { pointerType: 'mouse', pointerId: 2 });
    expect(start(container, '/d/a.txt').dt.setData).toHaveBeenCalledWith(MOVE, '/d/a.txt');
  });

  it('makes rows draggable with rename and not with delete alone', async () => {
    const a = await mount();
    expect(at(a.container, '/d/a.txt').getAttribute('draggable')).toBe('true');
    expect(at(a.container, '/d/sub/').getAttribute('draggable')).toBe('true');
    a.unmount();
    resetAll();
    const b = await mount({ defaultCan: ['delete'] });
    expect(at(b.container, '/d/a.txt').getAttribute('draggable')).toBeNull();
    const ev = start(b.container, '/d/a.txt');
    expect(ev.dt.setData).not.toHaveBeenCalled();
    const over = hover(b.container, '/d/sub/');
    expect(over.defaultPrevented).toBe(false);
  });

  it('drags a file with read and delete into a folder with upload and no rename', async () => {
    const { container, writes } = await mount({ can: { [D]: ['read', 'delete'], '/d/sub/': ['read', 'upload'] } });
    expect(start(container, '/d/a.txt').dt.setData).toHaveBeenCalledWith(MOVE, '/d/a.txt');
    expect(hover(container, '/d/sub/').defaultPrevented).toBe(true);
    at(container, '/d/sub/').dispatchEvent(drag('drop'));
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/a.txt', dest: '/d/sub/' });
  });

  it.each(['pending', 'loaded'])('blocks a folder drop with upload but no mkdir or rename (%s listing)', async (listing) => {
    const { container, writes } = await mount({ can: { '/d/two/': ['read', 'upload'] } }, {
      ...tree(),
      '/d/': [entry(D, 'one', 'directory'), entry(D, 'two', 'directory')],
      '/d/two/': [],
    });
    start(container, '/d/one/');
    hover(container, '/d/two/');
    if (listing === 'loaded') {
      await settle();
      expect(hover(container, '/d/two/').defaultPrevented).toBe(false);
      expect(container.querySelector('.drop-to')).toBeNull();
    }
    at(container, '/d/two/').dispatchEvent(drag('drop'));
    await settle();
    expect(writes).toHaveLength(0);
  });

  it('is not draggable while its name is edited inline', async () => {
    const { container } = await mount();
    select(D, '/d/a.txt');
    flush();
    press('F2');
    expect(container.querySelector('[aria-label="Rename a.txt"]')).not.toBeNull();
    expect(at(container, '/d/a.txt').getAttribute('draggable')).toBeNull();
    expect(at(container, '/d/b.txt').getAttribute('draggable')).toBe('true');
  });

  it('does not start a move from a drag inside the inline rename input', async () => {
    const { container } = await mount();
    select(D, '/d/a.txt');
    flush();
    press('F2');
    const input = container.querySelector<HTMLInputElement>('[aria-label="Rename a.txt"]')!;
    const ev = drag('dragstart', []);
    input.dispatchEvent(ev);
    flush();
    expect(ev.dt.setData).not.toHaveBeenCalled();
    // Even if the row were draggable, a drag that begins in the field never moves it.
    at(container, '/d/a.txt').setAttribute('draggable', 'true');
    const again = drag('dragstart', []);
    input.dispatchEvent(again);
    flush();
    expect(again.dt.setData).not.toHaveBeenCalled();
    hover(container, '/d/sub/');
    expect(container.querySelector('.drop-to')).toBeNull();
  });

  it('keeps the selection when another entry is dragged away', async () => {
    const { container, writes } = await mount();
    select(D, '/d/c.txt');
    flush();
    start(container, '/d/a.txt');
    hover(container, '/d/sub/');
    at(container, '/d/sub/').dispatchEvent(drag('drop'));
    await settle();
    expect(writes).toHaveLength(1);
    expect(container.querySelector('[data-path="/d/a.txt"]')).toBeNull();
    expect(selection()).toBe('/d/c.txt');
  });

  it('moves the selection to the neighbour when the selected entry is dragged away', async () => {
    const { container } = await mount();
    select(D, '/d/a.txt');
    flush();
    start(container, '/d/a.txt');
    hover(container, '/d/sub/');
    at(container, '/d/sub/').dispatchEvent(drag('drop'));
    await settle();
    expect(selection()).toBe('/d/b.txt');
  });

  it('sets the payload on dragstart', async () => {
    const { container } = await mount();
    const ev = start(container, '/d/a.txt');
    expect(ev.dt.setData).toHaveBeenCalledWith(MOVE, '/d/a.txt');
    expect(ev.dt.effectAllowed).toBe('move');
  });

  it('marks a folder row as the target, and nothing else', async () => {
    const { container } = await mount();
    start(container, '/d/a.txt');
    const ev = hover(container, '/d/sub/', 'dragenter');
    expect(ev.defaultPrevented).toBe(true);
    expect(ev.dt.dropEffect).toBe('move');
    expect(at(container, '/d/sub/').classList.contains('drop-to')).toBe(true);
    // A file row: no target, and the event is not cancelled.
    const file = hover(container, '/d/b.txt');
    expect(file.defaultPrevented).toBe(false);
    expect(container.querySelector('.drop-to')).toBeNull();
    hover(container, '/d/sub/');
    expect(container.querySelectorAll('.drop-to')).toHaveLength(1);
    // Leaving the row clears it.
    at(container, '/d/sub/').dispatchEvent(drag('dragleave'));
    flush();
    expect(container.querySelector('.drop-to')).toBeNull();
  });

  it("doesn't accept a folder on its own row", async () => {
    const { container } = await mount();
    start(container, '/d/sub/');
    const ev = hover(container, '/d/sub/');
    expect(ev.defaultPrevented).toBe(false);
    expect(container.querySelector('.drop-to')).toBeNull();
  });

  it('ignores an over event when nothing of ours is dragged', async () => {
    const { container } = await mount();
    const ev = hover(container, '/d/sub/');
    expect(ev.defaultPrevented).toBe(false);
    expect(container.querySelector('.drop-to')).toBeNull();
  });

  it('moves the entry on drop and the row leaves', async () => {
    const { container, writes } = await mount();
    start(container, '/d/a.txt');
    hover(container, '/d/sub/');
    const drop = drag('drop');
    at(container, '/d/sub/').dispatchEvent(drop);
    expect(drop.defaultPrevented).toBe(true);
    await settle();
    expect(writes).toHaveLength(1);
    expect(writes[0].url).toBe('/__serv/api/fs/move');
    expect(writes[0].method).toBe('POST');
    expect(writes[0].headers['X-Serv-Write']).toBeDefined();
    expect(writes[0].body).toEqual({ path: '/d/a.txt', dest: '/d/sub/' });
    expect(container.querySelector('[data-path="/d/a.txt"]')).toBeNull();
    expect(container.querySelector('.drop-to')).toBeNull();
    expect(toasts()).toContain('Moved “a.txt” to /d/sub/');
  });

  it('moves a folder onto another folder', async () => {
    const { container, writes } = await mount({}, {
      ...tree(),
      '/d/': [entry(D, 'one', 'directory'), entry(D, 'two', 'directory')],
    });
    start(container, '/d/one/');
    hover(container, '/d/two/');
    at(container, '/d/two/').dispatchEvent(drag('drop'));
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/one/', dest: '/d/two/' });
  });

  it.each([false, true])('discards a pending drop after invalidation (multiple: %s)', async (multiple) => {
    const { container, fn, writes } = await mount();
    const path = '/d/sub/';
    const stale = listing(path, [], ALL);
    let answer!: (response: Response) => void;
    const pending = new Promise<Response>((resolve) => (answer = resolve));
    const normalFetch = fn.getMockImplementation()!;
    fn.mockImplementation((input, init) =>
      String(input).startsWith('/__serv/api/list') && new URL(String(input), 'http://x').searchParams.get('path') === path
        ? pending
        : normalFetch(input, init),
    );
    if (multiple) {
      setPicked(['/d/a.txt', '/d/b.txt']);
      flush();
    }
    start(container, '/d/a.txt');
    hover(container, path);
    const drop = hover(container, path, 'drop');
    expect(drop.defaultPrevented).toBe(true);
    listings.clear();
    answer(new Response(JSON.stringify(stale)));
    await settle();
    expect(writes).toHaveLength(0);
    expect(listings.get(path)).toBeUndefined();
  });

  it.each([false, true])('refreshes a settled hover before dropping (multiple: %s)', async (multiple) => {
    const { container, fn, writes, state } = await mount();
    const path = '/d/sub/';
    if (multiple) {
      setPicked(['/d/a.txt', '/d/b.txt']);
      flush();
    }
    start(container, '/d/a.txt');
    hover(container, path);
    await settle();
    expect(listings.get(path)?.can).toEqual(ALL);
    expect(container.querySelector('.drop-to')).not.toBeNull();
    listings.invalidate(path);
    flush();
    expect(container.querySelector('.drop-to')).toBeNull();
    const normalFetch = fn.getMockImplementation()!;
    fn.mockImplementation((input, init) => {
      if (String(input).startsWith('/__serv/api/list') && new URL(String(input), 'http://x').searchParams.get('path') === path) {
        state.listed[path]++;
        return Promise.resolve(new Response(JSON.stringify(listing(path, [], ['read']))));
      }
      return normalFetch(input, init);
    });
    hover(container, path, 'drop');
    await settle();
    expect(state.listed[path]).toBe(2);
    expect(writes).toHaveLength(0);
  });

  it("doesn't move on a drop over a file or the entry itself", async () => {
    const { container, writes } = await mount();
    start(container, '/d/a.txt');
    const drop = drag('drop');
    at(container, '/d/b.txt').dispatchEvent(drop);
    await settle();
    expect(drop.defaultPrevented).toBe(false);
    expect(writes).toHaveLength(0);
  });

  it('toasts the server message when the move fails', async () => {
    const { container, state, dirs } = await mount();
    state.fail = { status: 409, error: 'conflict', message: 'the destination already has that name' };
    start(container, '/d/a.txt');
    hover(container, '/d/sub/');
    at(container, '/d/sub/').dispatchEvent(drag('drop'));
    await settle();
    expect(toasts().join('\n')).toContain('the destination already has that name');
    expect(container.querySelector('[data-path="/d/a.txt"]')).not.toBeNull();
    expect(dirs['/d/'].some((e) => e.name === 'a.txt')).toBe(true);
  });

  it('clears the state on dragend', async () => {
    const { container, writes } = await mount();
    start(container, '/d/a.txt');
    hover(container, '/d/sub/');
    at(container, '/d/a.txt').dispatchEvent(drag('dragend'));
    flush();
    expect(container.querySelector('.drop-to')).toBeNull();
    // Nothing is remembered any more, so a later drop does nothing.
    at(container, '/d/sub/').dispatchEvent(drag('drop'));
    await settle();
    expect(writes).toHaveLength(0);
  });

  it('shows no upload overlay and queues no upload for an internal drag', async () => {
    const { container } = await mount();
    start(container, '/d/a.txt');
    const root = container.querySelector('.browser')!;
    root.dispatchEvent(drag('dragenter'));
    flush();
    expect(container.querySelector('[data-drop]')).toBeNull();
    hover(container, '/d/sub/');
    const drop = drag('drop');
    at(container, '/d/sub/').dispatchEvent(drop);
    await settle();
    expect(container.querySelector('[data-drop]')).toBeNull();
    expect(document.querySelector('.queue')).toBeNull();
  });

  it('never moves on a drag of files from outside', async () => {
    const { container, writes } = await mount();
    const files = (type: string) => drag(type, ['Files']);
    const root = container.querySelector('.browser')!;
    root.dispatchEvent(files('dragenter'));
    flush();
    // The upload overlay still shows for files.
    expect(container.querySelector('[data-drop]')).not.toBeNull();
    const over = files('dragover');
    at(container, '/d/sub/').dispatchEvent(over);
    flush();
    expect(container.querySelector('.drop-to')).toBeNull();
    const drop = files('drop');
    Object.defineProperty(drop.dt, 'items', { value: [] });
    at(container, '/d/sub/').dispatchEvent(drop);
    await settle();
    expect(writes.filter((w) => w.url.endsWith('/move'))).toHaveLength(0);
  });

  it('works on tiles in the grid view', async () => {
    setView('grid');
    const { container, writes } = await mount();
    expect(container.querySelector('[data-view=grid]')).not.toBeNull();
    expect(at(container, '/d/a.txt').getAttribute('draggable')).toBe('true');
    const ev = start(container, '/d/a.txt');
    expect(ev.dt.setData).toHaveBeenCalledWith(MOVE, '/d/a.txt');
    const over = hover(container, '/d/sub/');
    expect(over.defaultPrevented).toBe(true);
    expect(at(container, '/d/sub/').classList.contains('drop-to')).toBe(true);
    expect(hover(container, '/d/b.txt').defaultPrevented).toBe(false);
    hover(container, '/d/sub/');
    at(container, '/d/sub/').dispatchEvent(drag('drop'));
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/a.txt', dest: '/d/sub/' });
    expect(container.querySelector('[data-path="/d/a.txt"]')).toBeNull();
  });

  describe('a selection', () => {
    const [A, B, C] = ['/d/a.txt', '/d/b.txt', '/d/c.txt'];
    const selectedRows = (c: HTMLElement) =>
      [...c.querySelectorAll('[role=option][aria-selected=true]')].map((r) => r.getAttribute('data-path'));
    const pick = (...paths: string[]) => {
      setPicked(paths);
      flush();
    };
    /** Starts a drag whose `dataTransfer` takes a drag image, as a browser's does. */
    const grab = (c: HTMLElement, p: string) => {
      const setDragImage = vi.fn((image: Element) => expect(image.isConnected).toBe(true));
      const ev = drag('dragstart', []);
      Object.assign(ev.dt, { setDragImage });
      at(c, p).dispatchEvent(ev);
      flush();
      return { ev, setDragImage };
    };
    const dropOn = async (c: HTMLElement, p: string) => {
      hover(c, p);
      at(c, p).dispatchEvent(drag('drop'));
      await settle();
    };
    const folders = () => ({
      ...tree(),
      '/d/': [entry(D, 'one', 'directory'), entry(D, 'two', 'directory'), entry(D, 'a.txt', 'text')],
      '/d/one/': [],
      '/d/two/': [],
    });

    it('moves every selected entry when one of them is dragged', async () => {
      const { container, writes, state } = await mount();
      pick(A, B, C);
      grab(container, B);
      const before = state.listed[D];
      await dropOn(container, '/d/sub/');
      expect(writes.map((w) => w.body)).toEqual([A, B, C].map((path) => ({ path, dest: '/d/sub/' })));
      expect(state.listed[D] - before).toBe(1);
      expect(toasts()).toContain('Moved 3 items to /d/sub/');
      expect(container.querySelectorAll('[role=option]')).toHaveLength(1);
      expect(container.querySelector('.drop-to')).toBeNull();
    });

    it('moves only an entry from outside it, and keeps the selection', async () => {
      const { container, writes } = await mount();
      pick(B, C);
      const { setDragImage } = grab(container, A);
      await dropOn(container, '/d/sub/');
      expect(writes.map((w) => w.body)).toEqual([{ path: A, dest: '/d/sub/' }]);
      expect(selectedRows(container)).toEqual([B, C]);
      expect(setDragImage).not.toHaveBeenCalled();
    });

    it('shows the name and the count on the drag image until the drag ends', async () => {
      const { container } = await mount();
      pick(A, B, C);
      const { setDragImage } = grab(container, B);
      expect(setDragImage).toHaveBeenCalledOnce();
      const image = setDragImage.mock.calls[0][0];
      expect(image.querySelector('span')!.textContent).toBe('b.txt');
      expect(image.querySelector('b')!.textContent).toBe('3');
      at(container, B).dispatchEvent(drag('dragend'));
      expect(image.isConnected).toBe(false);
      expect(document.querySelector('.drag-img')).toBeNull();
    });

    it("keeps the browser's drag image for one selected entry", async () => {
      const { container } = await mount();
      pick(A);
      const { setDragImage } = grab(container, A);
      expect(setDragImage).not.toHaveBeenCalled();
      expect(document.querySelector('.drag-img')).toBeNull();
    });

    it('never drops onto a folder that is being dragged', async () => {
      const { container, writes } = await mount({}, folders());
      pick('/d/one/', A);
      start(container, A);
      hover(container, '/d/two/');
      expect(hover(container, '/d/one/').defaultPrevented).toBe(false);
      expect(container.querySelector('.drop-to')).toBeNull();
      at(container, '/d/one/').dispatchEvent(drag('drop'));
      await settle();
      expect(writes).toHaveLength(0);
      // That drop ended the drag, so grab again.
      start(container, A);
      await dropOn(container, '/d/two/');
      expect(writes.map((w) => w.body)).toEqual([
        { path: '/d/one/', dest: '/d/two/' },
        { path: A, dest: '/d/two/' },
      ]);
    });

    it('reports what failed on the drop and keeps it selected', async () => {
      const t = tree();
      t['/d/sub/'].push(entry('/d/sub/', 'b.txt'));
      const { container, writes } = await mount({}, t);
      pick(A, B, C);
      start(container, A);
      await dropOn(container, '/d/sub/');
      expect(writes).toHaveLength(3);
      const report = screen.getByRole('alertdialog', { name: 'Moved 2 of 3' });
      expect(report.querySelector('.dl-fails')).toHaveTextContent('b.txt' + 'that name is already taken');
      expect(selectedRows(container)).toEqual([B]);
    });

    it.each(['pending', 'loaded'])('refuses a folder that can take none of them (%s listing)', async (listing) => {
      const t = tree();
      t['/d/sub/'].push(entry('/d/sub/', 'a.txt'), entry('/d/sub/', 'b.txt'));
      const { container, writes } = await mount({}, t);
      pick(A, B);
      start(container, A);
      hover(container, '/d/sub/');
      if (listing === 'loaded') {
        await settle();
        expect(hover(container, '/d/sub/').defaultPrevented).toBe(false);
        expect(container.querySelector('.drop-to')).toBeNull();
      }
      at(container, '/d/sub/').dispatchEvent(drag('drop'));
      await settle();
      expect(writes).toHaveLength(0);
    });

    it('works on tiles in the grid view', async () => {
      setView('grid');
      const { container, writes } = await mount();
      pick(A, C);
      const { setDragImage } = grab(container, C);
      expect(setDragImage).toHaveBeenCalledOnce();
      await dropOn(container, '/d/sub/');
      expect(writes.map((w) => w.body)).toEqual([A, C].map((path) => ({ path, dest: '/d/sub/' })));
      expect(toasts()).toContain('Moved 2 items to /d/sub/');
    });
  });
});

describe('moving several', () => {
  const selectedRows = (c: HTMLElement) =>
    [...c.querySelectorAll('[role=option][aria-selected=true]')].map((r) => r.getAttribute('data-path'));
  const openFor = async (...paths: string[]) => {
    setPicked(paths);
    flush();
    press('M', { shiftKey: true });
    await settle();
  };
  const spaced = () => {
    const t = tree();
    t['/d/'] = [...t['/d/'], entry(D, 'my file.txt')];
    return t;
  };
  const go = async () => {
    fireEvent.click(moveHere());
    await settle();
  };

  it('opens with the count and disables a selected folder as a destination', async () => {
    await mount();
    await openFor('/d/a.txt', '/d/b.txt', '/d/sub/');
    expect(screen.getByRole('dialog', { name: 'Move 3 items' })).toHaveTextContent('Move them to /d/');
    expect(hint()).toHaveTextContent("They're already in this folder.");
    fireEvent.click(screen.getByRole('button', { name: /^Up to/ }));
    await settle();
    await enter('d');
    expect(folderRow('sub')).toBeDisabled();
  });

  it('sends one encoded request each, refreshes once and says how many went', async () => {
    const { container, writes, state } = await mount({}, spaced());
    await openFor('/d/a.txt', '/d/b.txt', '/d/my file.txt');
    await enter('sub');
    expect(hint()).toHaveTextContent('');
    const before = state.listed['/d/'];
    await go();
    expect(writes.map((w) => w.body)).toEqual([
      { path: '/d/a.txt', dest: '/d/sub/' },
      { path: '/d/b.txt', dest: '/d/sub/' },
      { path: '/d/my%20file.txt', dest: '/d/sub/' },
    ]);
    expect(state.listed['/d/'] - before).toBe(1);
    expect(toasts()).toContain('Moved 3 items to /d/sub/');
    expect(screen.queryByRole('dialog')).toBeNull();
    // The entry that took the first one's place.
    expect(selectedRows(container)).toEqual(['/d/c.txt']);
  });

  it('counts the names already taken, and reports them after moving the rest', async () => {
    const t = tree();
    t['/d/sub/'].push(entry('/d/sub/', 'b.txt'));
    const { container, writes } = await mount({}, t);
    await openFor('/d/a.txt', '/d/b.txt', '/d/c.txt');
    await enter('sub');
    expect(hint()).toHaveTextContent("1 of 3 already exists here and won't be moved.");
    expect(moveHere()).not.toBeDisabled();
    await go();
    expect(writes).toHaveLength(3);
    const report = screen.getByRole('alertdialog', { name: 'Moved 2 of 3' });
    expect(report.querySelector('.dl-fails')).toHaveTextContent('b.txt' + 'that name is already taken');
    expect(selectedRows(container)).toEqual(['/d/b.txt']);
  });

  it('turns Move here off when nothing can move', async () => {
    const t = tree();
    t['/d/sub/'].push(entry('/d/sub/', 'a.txt'), entry('/d/sub/', 'b.txt'));
    await mount({}, t);
    await openFor('/d/a.txt', '/d/b.txt');
    await enter('sub');
    expect(hint()).toHaveTextContent("2 of 2 already exist here and won't be moved.");
    expect(moveHere()).toBeDisabled();
  });

  it('turns Move here off where the grants take none of them', async () => {
    await mount({ can: { '/d/sub/': ['read'] } });
    await openFor('/d/a.txt', '/d/b.txt');
    await enter('sub');
    expect(hint()).toHaveTextContent("Moving into this folder isn't allowed.");
    expect(moveHere()).toBeDisabled();
  });

  it('drops the listings and sizes as a single move does', async () => {
    await mount();
    for (const d of ['/', '/d/sub/inner/']) listings.set(d, false, listing(d, []));
    const forget = vi.spyOn(sizes, 'forget');
    await openFor('/d/a.txt', '/d/b.txt');
    await enter('sub');
    await go();
    expect(listings.get('/d/sub/', false)).toBeUndefined();
    expect(listings.get('/', false)).toBeDefined();
    expect(listings.get('/d/sub/inner/', false)).toBeDefined();
    expect(forget).toHaveBeenCalledOnce();
    expect([...forget.mock.calls[0][0]].sort()).toEqual(['/', '/d/', '/d/sub/']);
  });

  it('drops every listing when a folder is among them', async () => {
    await mount();
    listings.set('/d/sub/inner/', false, listing('/d/sub/inner/', []));
    await openFor('/d/a.txt', '/d/sub/');
    fireEvent.click(screen.getByRole('button', { name: /^Up to/ }));
    await settle();
    await enter('top');
    await go();
    expect(listings.get('/d/sub/inner/', false)).toBeUndefined();
    expect(toasts()).toContain('Moved 2 items to /top/');
  });
});

describe('the picker with several served folders', () => {
  const V = '/Videos/';
  const served = (): Record<string, Entry[]> => ({
    '/': [entry('/', 'Photos', 'directory'), entry('/', 'Videos', 'directory')],
    // A file with a root's name, which would otherwise be said to exist at the top level.
    [V]: [entry(V, 'a.mp4', 'video'), entry(V, 'Photos', 'text')],
    '/Photos/': [],
  });
  const at = () => mount({ info: MULTI_INFO, can: { '/': ['read'] } }, served(), V);
  const goUp = async () => {
    fireEvent.click(dlg().querySelector('.mv-up')!);
    await settle();
  };

  it("at the top level asks for a folder and can't confirm", async () => {
    const { container, writes } = await at();
    openFromRow(container, '/Videos/Photos');
    await settle();
    await goUp();
    expect(dlg().querySelector('.path')!.textContent).toBe('/');
    expect(dlg().querySelector('.mv-up')).toBeNull();
    expect(rowNames()).toEqual(['Photos', 'Videos']);
    expect(hint().textContent).toBe('Choose a folder to move into.');
    expect(hint()).not.toHaveClass('err');
    expect(moveHere()).toBeDisabled();
    expect(writes).toHaveLength(0);
  });

  it('asks the same for a selection of several', async () => {
    await at();
    setPicked(['/Videos/a.mp4', '/Videos/Photos']);
    flush();
    press('M', { shiftKey: true });
    await settle();
    await goUp();
    expect(hint().textContent).toBe('Choose a folder to move into.');
    expect(moveHere()).toBeDisabled();
  });

  it('goes up from one root and down into another', async () => {
    const { container, writes, dirs } = await at();
    openFromRow(container, '/Videos/a.mp4');
    await settle();
    expect(dlg().querySelector('.mv-up')!.textContent).toBe('Up to /');
    await goUp();
    await enter('Photos');
    expect(dlg().querySelector('.path')!.textContent).toBe('/Photos/');
    expect(moveHere()).not.toBeDisabled();
    fireEvent.click(moveHere());
    await settle();
    expect(writes.map((w) => w.body)).toEqual([{ path: '/Videos/a.mp4', dest: '/Photos/' }]);
    expect(dirs['/Photos/'].map((e) => e.path)).toEqual(['/Photos/a.mp4']);
    expect(toasts()).toContain('Moved “a.mp4” to /Photos/');
  });

  it('says nothing of it with a single root', async () => {
    const { container } = await mount();
    openFromRow(container, '/d/a.txt');
    await settle();
    await goUp();
    expect(dlg().querySelector('.path')!.textContent).toBe('/');
    expect(hint().textContent).not.toContain('Choose a folder');
    expect(moveHere()).not.toBeDisabled();
  });
});
