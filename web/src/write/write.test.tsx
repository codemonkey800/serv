import { fireEvent, render, screen, within } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { listings } from '../api/cache';
import type { Entry, Listing, Op } from '../api/types';
import { Browser } from '../browser';
import { setView } from '../browser/order';
import { browserHandle } from '../browser/hooks';
import { select, selection, setPicked } from '../browser/selection';
import { sizes } from '../browser/sizes';
import { entry, fakeLayout, go, INFO, listing, MULTI_INFO, press, resetAll, settle, stubServer } from '../browser/testutil';
import { ToastHost } from '../lib/toast';
import { browseUrl, navigate } from '../app/router';
import { WriteLayer } from '.';
import { uploadKey } from './upload-store';
import type { SendRequest, Transfer } from './uploads';

const D = '/d/';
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

interface WriteCall {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: Record<string, unknown>;
}

/**
 * A fake server with a mutable folder. Write routes apply to it; everything else goes to the
 * browser's stub. `fail` makes the next write answer with that status and message.
 */
const ALL_OPS: Op[] = ['read', 'upload', 'mkdir', 'rename', 'delete'];

interface ServerOptions {
  writable?: boolean;
  maxUpload?: number | null;
  can?: Op[];
  trashExpiry?: number | null;
  user?: string | null;
  uploadExpiry?: number;
}

function server(initial: Entry[], opts: ServerOptions = {}) {
  const info = {
    ...INFO,
    writable: opts.writable ?? true,
    maxUpload: opts.maxUpload ?? null,
    trashExpiry: opts.trashExpiry ?? null,
    user: opts.user ?? null,
    uploadExpiry: opts.uploadExpiry ?? 86400,
  };
  // `info` is read on every request, so a test can change it to stand for a restarted server.
  const state = {
    info,
    entries: [...initial],
    fail: null as null | { status: number; error: string; message: string },
    /** Deletes of these paths are refused with this 409 message. */
    refuse: {} as Record<string, string>,
    /** While set, a delete waits for it before it answers. */
    gate: null as null | Promise<void>,
  };
  const lists: Record<string, Listing> = {};
  const sync = () => (lists[D] = listing(D, state.entries, opts.can ?? ALL_OPS));
  sync();
  const base = stubServer({
    info,
    lists,
    size: () => ({ bytes: 5 * 1024 * 1024, files: 12, partial: false }),
  });
  const writes: WriteCall[] = [];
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
    const target = decodeURIComponent(String(body.path));
    if (url.endsWith('/mkdir')) {
      const e = entry(target, String(body.name), 'directory');
      state.entries.push(e);
      return json(e);
    }
    if (url.endsWith('/rename')) {
      const old = state.entries.find((e) => e.path === target)!;
      const e = entry(D, String(body.newName), old.kind, { isDir: old.isDir });
      if (old.isDir) e.path = D + body.newName + '/';
      state.entries = state.entries.map((x) => (x === old ? e : x));
      return json(e);
    }
    if (url.endsWith('/delete')) {
      await state.gate;
      if (state.refuse[target]) return json({ error: 'conflict', message: state.refuse[target] }, 409);
      state.entries = state.entries.filter((e) => e.path !== target);
      return json({ ok: true });
    }
    return json({ error: 'not_found', message: 'not found' }, 404);
  });
  vi.stubGlobal('fetch', fn);
  return { state, writes, fn };
}

const files = () => [
  entry(D, 'a.txt', 'text', { size: 10 }),
  entry(D, 'b.txt', 'text', { size: 20 }),
  entry(D, 'c.txt', 'text', { size: 30 }),
  entry(D, 'sub', 'directory'),
];

/** A manual upload sender, so tests control each request. */
function sender() {
  const calls: { req: SendRequest; reply: (s: number, b?: unknown) => void; aborted: boolean }[] = [];
  const send = vi.fn((req: SendRequest): Transfer => {
    let ok!: (r: { status: number; body: string }) => void;
    const done = new Promise<{ status: number; body: string }>((r) => (ok = r));
    const c = {
      req,
      aborted: false,
      reply: (s: number, b: unknown = {}) => ok({ status: s, body: JSON.stringify(b) }),
    };
    calls.push(c);
    return {
      abort: () => {
        c.aborted = true;
        ok({ status: -1, body: '' });
      },
      done,
    };
  });
  return { send, calls };
}

/** `send: null` mounts the layer as the app does, with the real sender. */
async function mount(entries: Entry[] = files(), opts: ServerOptions = {}, send: ReturnType<typeof sender>['send'] | null = sender().send) {
  const s = server(entries, opts);
  go(D);
  const r = render(() => (
    <div class="app">
      <Browser />
      <WriteLayer send={send ?? undefined} />
      <ToastHost />
    </div>
  ));
  await settle();
  return { ...r, ...s };
}

const names = (c: HTMLElement) => [...c.querySelectorAll('[role=option]')].map((r) => r.getAttribute('data-path'));
/** The `⋯` button of an entry. */
const more = (c: HTMLElement, p: string) => c.querySelector<HTMLButtonElement>(`[data-path="${p}"] .more`)!;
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
const menuItems = () =>
  screen
    .queryAllByRole('menuitem')
    .map((b) => b.textContent!)
    .filter((t) => !READ_ITEMS.includes(t));
const openMenu = (c: HTMLElement, p: string) => {
  fireEvent.click(more(c, p));
  flush();
};
/** Picks an item of an entry's menu, opened from its `⋯`. */
const choose = (c: HTMLElement, p: string, item: RegExp) => {
  openMenu(c, p);
  fireEvent.click(screen.getByRole('menuitem', { name: item }));
  flush();
};
const closeMenu = () => {
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  flush();
};
const ALL_ITEMS = ['Open↵', 'RenameF2', 'Move to…Shift+M', 'Copy to…', 'Duplicate', 'DeleteDel'];
const toasts = () => [...document.querySelectorAll('.toast')].map((t) => t.textContent);

describe('write layer gating', () => {
  it('renders nothing when the server is not writable', async () => {
    const { container } = await mount(files(), { writable: false });
    expect(container.querySelector('[data-write]')).toBeNull();
    openMenu(container, '/d/b.txt');
    expect(menuItems()).toEqual(['Open↵']);
    closeMenu();
    press('F2');
    press('Delete');
    expect(screen.queryByRole('alertdialog')).toBeNull();
    press('N', { shiftKey: true });
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('adds buttons and menu actions when writable', async () => {
    const { container } = await mount();
    expect(container.querySelector('[data-write]')).not.toBeNull();
    expect(screen.getByRole('button', { name: /New folder/ })).toBeInTheDocument();
    expect(container.querySelectorAll('.more')).toHaveLength(4);
    openMenu(container, '/d/b.txt');
    expect(menuItems()).toEqual(ALL_ITEMS);
  });
});

describe('new folder', () => {
  it('opens from the button, validates, creates, refreshes and selects', async () => {
    const { container, writes } = await mount();
    fireEvent.click(screen.getByRole('button', { name: /New folder/ }));
    flush();
    const input = screen.getByLabelText('Folder name') as HTMLInputElement;
    expect(input.value).toBe('New folder');
    const create = screen.getByRole('button', { name: 'Create folder' });

    fireEvent.input(input, { target: { value: 'sub' } });
    flush();
    expect(screen.getByText('An item named “sub” already exists here.')).toBeInTheDocument();
    expect(create).toBeDisabled();
    fireEvent.input(input, { target: { value: 'a/b' } });
    flush();
    expect(create).toBeDisabled();

    fireEvent.input(input, { target: { value: 'new one' } });
    flush();
    expect(create).not.toBeDisabled();
    fireEvent.submit(input.closest('form')!);
    await settle();
    expect(writes).toHaveLength(1);
    expect(writes[0]).toMatchObject({ method: 'POST', body: { path: '/d/', name: 'new one' } });
    expect(writes[0].headers['X-Serv-Write']).toBe('1');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(names(container)).toContain('/d/new one/');
    expect(selection()).toBe('/d/new one/');
  });

  it('opens with Shift+N and closes with Escape', async () => {
    await mount();
    press('N', { shiftKey: true });
    expect(screen.getByRole('dialog', { name: 'New folder' })).toBeInTheDocument();
    press('Escape');
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('shows the server message as a toast and keeps the dialog open', async () => {
    const { state } = await mount();
    press('N', { shiftKey: true });
    state.fail = { status: 403, error: 'forbidden', message: 'dotfiles are disabled' };
    fireEvent.input(screen.getByLabelText('Folder name'), { target: { value: '.hidden' } });
    flush();
    fireEvent.submit(screen.getByRole('dialog'));
    await settle();
    expect(toasts().some((t) => t?.includes('dotfiles are disabled'))).toBe(true);
    expect(screen.getByRole('dialog')).toHaveTextContent('dotfiles are disabled');
  });

  it('percent-encodes the folder path in the body', async () => {
    const s = server([]);
    const lists = { '/a b/': listing('/a b/', [], ALL_OPS) };
    const base = stubServer({ info: { ...INFO, writable: true }, lists });
    const fn = vi.fn(async (u: RequestInfo | URL, init?: RequestInit) =>
      String(u).startsWith('/__serv/api/fs/')
        ? new Response(JSON.stringify(entry('/a b/', 'x', 'directory')), { status: 200 })
        : base(u, init),
    );
    vi.stubGlobal('fetch', fn);
    void s;
    go('/a%20b/');
    render(() => (
      <div class="app">
        <Browser />
        <WriteLayer />
      </div>
    ));
    await settle();
    press('N', { shiftKey: true });
    fireEvent.submit(screen.getByRole('dialog'));
    await settle();
    const call = fn.mock.calls.find((c) => String(c[0]).endsWith('/mkdir'))!;
    expect(JSON.parse(String(call[1]?.body))).toEqual({ path: '/a%20b/', name: 'New folder' });
  });
});

describe('rename', () => {
  it('F2 edits inline in the list; Enter commits and keeps it selected', async () => {
    const { container, writes } = await mount();
    press('j');
    press('j');
    expect(selection()).toBe('/d/a.txt');
    press('F2');
    const input = screen.getByLabelText('Rename a.txt') as HTMLInputElement;
    expect(input.closest('.row')?.getAttribute('data-path')).toBe('/d/a.txt');
    expect(document.activeElement).toBe(input);
    expect([input.selectionStart, input.selectionEnd]).toEqual([0, 1]);
    // Browser shortcuts don't fire while typing.
    fireEvent.keyDown(input, { key: 'j' });
    expect(selection()).toBe('/d/a.txt');
    input.value = 'z.txt';
    fireEvent.keyDown(input, { key: 'Enter' });
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/a.txt', newName: 'z.txt' });
    expect(writes[0].headers['X-Serv-Write']).toBe('1');
    expect(container.querySelector('.ren')).toBeNull();
    expect(names(container)).toContain('/d/z.txt');
    expect(selection()).toBe('/d/z.txt');
  });

  it('Esc cancels an inline rename without a request', async () => {
    const { container, writes } = await mount();
    press('j');
    press('j');
    press('F2');
    const input = screen.getByLabelText('Rename a.txt') as HTMLInputElement;
    input.value = 'zzz';
    fireEvent.keyDown(input, { key: 'Escape' });
    await settle();
    expect(container.querySelector('.ren')).toBeNull();
    expect(writes).toHaveLength(0);
  });

  it('rejects a taken name inline without a request', async () => {
    const { writes } = await mount();
    press('j');
    press('j');
    press('F2');
    const input = screen.getByLabelText('Rename a.txt') as HTMLInputElement;
    input.value = 'b.txt';
    fireEvent.keyDown(input, { key: 'Enter' });
    await settle();
    expect(writes).toHaveLength(0);
    expect(input.getAttribute('aria-invalid')).toBe('true');
    expect(toasts().some((t) => t?.includes('already exists'))).toBe(true);
  });

  it("Rename in the ⋯ menu starts the inline edit", async () => {
    const { container } = await mount();
    choose(container, '/d/b.txt', /Rename/);
    await settle();
    expect(document.activeElement).toBe(screen.getByLabelText('Rename b.txt'));
  });

  it('uses a dialog in the grid view', async () => {
    const { writes } = await mount();
    setView('grid');
    flush();
    press('ArrowRight');
    press('ArrowRight');
    expect(selection()).toBe('/d/a.txt');
    press('F2');
    const dlg = screen.getByRole('dialog', { name: 'Rename' });
    const input = screen.getByLabelText('New name') as HTMLInputElement;
    expect(input.value).toBe('a.txt');
    fireEvent.input(input, { target: { value: 'q.txt' } });
    flush();
    fireEvent.submit(dlg);
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/a.txt', newName: 'q.txt' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(selection()).toBe('/d/q.txt');
  });

  it('opens from the row context menu', async () => {
    const { container } = await mount();
    const row = container.querySelector('[data-path="/d/c.txt"]')!;
    fireEvent.contextMenu(row, { clientX: 20, clientY: 30 });
    flush();
    expect(selection()).toBe('/d/c.txt');
    const menu = screen.getByRole('menu');
    fireEvent.click(screen.getByRole('menuitem', { name: /Rename/ }));
    flush();
    expect(menu.isConnected).toBe(false);
    expect(screen.getByLabelText('Rename c.txt')).toBeInTheDocument();
  });
});

describe('delete', () => {
  it('Delete asks, names the item, says it is permanent, then deletes and selects the next', async () => {
    const { container, writes } = await mount();
    press('j');
    press('j');
    expect(selection()).toBe('/d/a.txt');
    press('Delete');
    const dlg = screen.getByRole('alertdialog');
    expect(dlg).toHaveTextContent('Delete “a.txt” permanently?');
    expect(dlg).toHaveTextContent("This can't be undone.");
    expect(writes).toHaveLength(0);
    fireEvent.click(screen.getByRole('button', { name: /Delete permanently/ }));
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/a.txt', recursive: false });
    expect(writes[0].headers['X-Serv-Write']).toBe('1');
    expect(names(container)).not.toContain('/d/a.txt');
    expect(selection()).toBe('/d/b.txt');
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('⌘⌫ opens it too, and Keep cancels', async () => {
    const { writes } = await mount();
    press('j');
    press('Backspace', { metaKey: true });
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /^Keep/ }));
    flush();
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(writes).toHaveLength(0);
  });

  it('a folder shows its computed size first, then deletes recursively', async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const { fn, writes } = await mount();
    const real = fn.getMockImplementation()!;
    fn.mockImplementation(async (u, init) => {
      if (String(u).startsWith('/__serv/api/size')) await gate;
      return real(u, init);
    });
    // Folders sort first: the first row is sub/.
    press('j');
    expect(selection()).toBe('/d/sub/');
    press('Delete');
    const del = screen.getByRole('button', { name: /Delete permanently/ });
    expect(del).toBeDisabled();
    expect(screen.getByRole('alertdialog')).toHaveTextContent('Delete “sub” permanently?');
    release();
    await settle();
    expect(screen.getByRole('alertdialog')).toHaveTextContent('5.0 MB · 12 files');
    expect(del).not.toBeDisabled();
    fireEvent.click(del);
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/sub/', recursive: true });
  });

  it('the last entry deleted leaves the previous one selected', async () => {
    const { container } = await mount();
    press('G', { shiftKey: true });
    expect(selection()).toBe('/d/c.txt');
    choose(container, '/d/c.txt', /^Delete/);
    fireEvent.click(screen.getByRole('button', { name: /Delete permanently/ }));
    await settle();
    expect(selection()).toBe('/d/b.txt');
  });

  it('a server error shows as a toast', async () => {
    const { state } = await mount();
    press('j');
    press('j');
    press('Delete');
    state.fail = { status: 409, error: 'conflict', message: "the folder isn't empty" };
    fireEvent.click(screen.getByRole('button', { name: /Delete permanently/ }));
    await settle();
    expect(toasts().some((t) => t?.includes("the folder isn't empty"))).toBe(true);
  });
});

describe('delete with the trash on', () => {
  const opts = { trashExpiry: 30 * 86400 };

  it('a file: says it goes to the trash and for how long, then sends the same delete', async () => {
    const { container, writes } = await mount(files(), opts);
    press('j');
    press('j');
    press('Delete');
    const dlg = screen.getByRole('alertdialog');
    expect(dlg.querySelector('h2')!.textContent).toBe('Delete “a.txt”?');
    expect(dlg).toHaveTextContent('It goes to the trash.');
    expect(dlg).toHaveTextContent("The file is moved to serv's trash and removed for good after 30 days.");
    expect(dlg).toHaveTextContent('Until then, whoever runs this server can restore it from disk.');
    expect(dlg.textContent).not.toContain("can't be undone");
    expect(dlg.textContent).not.toContain('permanently');
    expect(writes).toHaveLength(0);
    fireEvent.click(screen.getByRole('button', { name: /Move to trash/ }));
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/a.txt', recursive: false, trash: true });
    expect(writes[0].headers['X-Serv-Write']).toBe('1');
    expect(names(container)).not.toContain('/d/a.txt');
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('a server restarted without the trash refuses, and the next dialog says it is permanent', async () => {
    const { container, state, writes } = await mount(files(), opts);
    press('j');
    press('j');
    press('Delete');
    state.info.trashExpiry = null;
    state.fail = { status: 409, error: 'conflict', message: "serv isn't running with --trash" };
    fireEvent.click(screen.getByRole('button', { name: /Move to trash/ }));
    await settle();
    expect(toasts().some((t) => t?.includes("isn't running with --trash"))).toBe(true);
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(names(container)).toContain('/d/a.txt');

    press('Delete');
    expect(screen.getByRole('alertdialog').querySelector('h2')!.textContent).toBe('Delete “a.txt” permanently?');
    fireEvent.click(screen.getByRole('button', { name: /Delete permanently/ }));
    await settle();
    expect(writes[1].body).toEqual({ path: '/d/a.txt', recursive: false });
    expect(names(container)).not.toContain('/d/a.txt');
  });

  it('another refusal leaves the dialog open while the trash is still on', async () => {
    const { state } = await mount(files(), opts);
    press('j');
    press('j');
    press('Delete');
    state.fail = { status: 409, error: 'conflict', message: 'this is in use' };
    fireEvent.click(screen.getByRole('button', { name: /Move to trash/ }));
    await settle();
    expect(toasts().some((t) => t?.includes('this is in use'))).toBe(true);
    expect(screen.getByRole('alertdialog').querySelector('h2')!.textContent).toBe('Delete “a.txt”?');
  });

  it('a folder: says the folder and everything in it are moved', async () => {
    const { writes } = await mount(files(), opts);
    press('j');
    press('Delete');
    await settle();
    const dlg = screen.getByRole('alertdialog');
    expect(dlg.querySelector('h2')!.textContent).toBe('Delete “sub”?');
    expect(dlg).toHaveTextContent("The folder and everything in it are moved to serv's trash and removed for good after 30 days.");
    expect(dlg.textContent).not.toContain('permanently');
    fireEvent.click(screen.getByRole('button', { name: /Move to trash/ }));
    await settle();
    expect(writes[0].body).toEqual({ path: '/d/sub/', recursive: true, trash: true });
  });
});

describe('cache invalidation', () => {
  async function setup() {
    const r = await mount();
    const listCount = () => r.fn.mock.calls.filter((c) => String(c[0]).startsWith('/__serv/api/list')).length;
    const inv = vi.spyOn(listings, 'invalidate');
    const clear = vi.spyOn(listings, 'clear');
    return { ...r, listCount, inv, clear, before: listCount() };
  }

  it('after mkdir: drops the folder listing and refetches it', async () => {
    const { listCount, inv, before } = await setup();
    press('N', { shiftKey: true });
    fireEvent.submit(screen.getByRole('dialog'));
    await settle();
    expect(inv).toHaveBeenCalledWith('/d/');
    expect(listCount()).toBe(before + 1);
    expect(listings.get('/d/')?.entries.some((e) => e.name === 'New folder')).toBe(true);
  });

  it('after renaming a file: drops the folder listing and refetches it', async () => {
    const { listCount, inv, before } = await setup();
    press('j');
    press('j');
    press('F2');
    const input = document.querySelector('.ren input') as HTMLInputElement;
    input.value = 'renamed.txt';
    fireEvent.keyDown(input, { key: 'Enter' });
    await settle();
    expect(inv).toHaveBeenCalledWith('/d/');
    expect(listCount()).toBe(before + 1);
    expect(listings.get('/d/')?.entries.some((e) => e.name === 'renamed.txt')).toBe(true);
  });

  it('after deleting a folder: drops every listing, since its subtree is gone', async () => {
    const { listCount, clear, before } = await setup();
    listings.set('/d/sub/', false, listing('/d/sub/', []));
    press('j');
    press('Delete');
    await settle();
    fireEvent.click(screen.getByRole('button', { name: /Delete permanently/ }));
    await settle();
    expect(clear).toHaveBeenCalled();
    expect(listings.get('/d/sub/')).toBeUndefined();
    expect(listCount()).toBe(before + 1);
  });
});

describe('uploads', () => {
  function dragEvent(type: string, items: unknown[] = []) {
    const ev = new Event(type, { bubbles: true, cancelable: true }) as DragEvent;
    const dt = {
      types: ['Files'],
      items: items.map((e) => ({ kind: 'file', webkitGetAsEntry: () => e })),
      files: [],
      dropEffect: 'none',
    };
    Object.defineProperty(ev, 'dataTransfer', { value: dt });
    return ev;
  }
  const fileEntry = (name: string) => ({
    isFile: true,
    isDirectory: false,
    name,
    file: (ok: (f: File) => void) => ok(new File([name], name)),
  });
  const dirEntry = (name: string, kids: unknown[]) => ({
    isFile: false,
    isDirectory: true,
    name,
    createReader: () => {
      let done = false;
      return { readEntries: (ok: (l: unknown[]) => void) => ok(done ? [] : ((done = true), kids)) };
    },
  });

  it('shows the drop overlay while dragging files and uploads a dropped folder', async () => {
    const { send, calls } = sender();
    const { container } = await mount(files(), {}, send);
    const root = container.querySelector('[data-browser]')!;
    root.dispatchEvent(dragEvent('dragenter', [{}, {}]));
    flush();
    const overlay = container.querySelector('[data-drop]')!;
    expect(overlay).toHaveTextContent('Drop to upload');
    expect(overlay).toHaveTextContent('/d/');
    expect(overlay).toHaveTextContent('2 items');
    root.dispatchEvent(dragEvent('dragleave'));
    flush();
    expect(container.querySelector('[data-drop]')).toBeNull();

    root.dispatchEvent(dragEvent('dragenter'));
    const drop = dragEvent('drop', [dirEntry('trip', [fileEntry('a.jpg'), dirEntry('day', [fileEntry('b.jpg')])]), fileEntry('x.md')]);
    root.dispatchEvent(drop);
    expect(drop.defaultPrevented).toBe(true);
    await settle();
    expect(container.querySelector('[data-drop]')).toBeNull();
    expect(calls.map((c) => [c.req.dir, c.req.name])).toEqual([
      ['/d/', 'trip/a.jpg'],
      ['/d/', 'trip/day/b.jpg'],
      ['/d/', 'x.md'],
    ]);
    const panel = screen.getByRole('region', { name: 'Uploads' });
    expect(panel).toHaveTextContent('Uploading');
    expect(panel.querySelectorAll('.q-i')).toHaveLength(3);
  });

  it("continues a remembered upload for the signed-in user within the server's upload expiry", async () => {
    const requests: { method: string; headers: Record<string, string> }[] = [];
    class SilentXhr {
      upload = {};
      onabort?: () => void;
      request = { method: '', headers: {} as Record<string, string> };
      open(method: string) {
        this.request.method = method;
        requests.push(this.request);
      }
      setRequestHeader(k: string, v: string) {
        this.request.headers[k] = v;
      }
      send() {}
      abort() {
        this.onabort?.();
      }
    }
    vi.stubGlobal('XMLHttpRequest', SilentXhr);
    // Two days old: kept by this server's expiry of a week, not by the 24 h default.
    const DAY = 24 * 60 * 60;
    const token = '0123456789abcdef0123456789abcdef';
    const key = uploadKey({ user: 'sam', dir: D, name: 'big.bin', size: 3, lastModified: 1000 })!;
    const { container } = await mount(files(), { user: 'sam', uploadExpiry: 7 * DAY }, null);
    localStorage.setItem(key, JSON.stringify({ token, at: Date.now() - 2 * DAY * 1000 }));

    const input = container.querySelector('[data-upload-input]') as HTMLInputElement;
    Object.defineProperty(input, 'files', { value: [new File(['abc'], 'big.bin', { lastModified: 1000 })], configurable: true });
    fireEvent.change(input);
    flush();
    expect(requests).toHaveLength(1);
    expect(requests[0]).toMatchObject({ method: 'HEAD', headers: { 'Upload-Token': token } });
    fireEvent.click(screen.getByRole('button', { name: 'Cancel upload of big.bin' }));
    flush();
  });

  it('the picker queues files, a finished upload refreshes the folder, and cancel works', async () => {
    const { send, calls } = sender();
    const { container, state, fn } = await mount(files(), {}, send);
    const input = container.querySelector('[data-upload-input]') as HTMLInputElement;
    const f = [new File(['1'], 'n1.txt'), new File(['2'], 'n2.txt'), new File(['3'], 'n3.txt'), new File(['4'], 'n4.txt')];
    Object.defineProperty(input, 'files', { value: f, configurable: true });
    fireEvent.change(input);
    flush();
    expect(calls).toHaveLength(3);
    const panel = screen.getByRole('region', { name: 'Uploads' });
    expect(panel.querySelector('[data-status=waiting]')).toHaveTextContent('n4.txt');

    const lists = () => fn.mock.calls.filter((c) => String(c[0]).startsWith('/__serv/api/list')).length;
    const before = lists();
    state.entries.push(entry(D, 'n1.txt'));
    calls[0].reply(200, entry(D, 'n1.txt'));
    await settle();
    expect(lists()).toBe(before + 1);
    expect(names(container)).toContain('/d/n1.txt');
    expect(panel.querySelector('[data-status=done]')).toHaveTextContent('Done');

    fireEvent.click(screen.getByRole('button', { name: 'Cancel upload of n2.txt' }));
    flush();
    expect(calls[1].aborted).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: 'Cancel all' }));
    await settle();
    expect(calls.filter((c) => c.aborted)).toHaveLength(calls.length - 1);
    expect(panel).toHaveTextContent('Uploaded 1 of 4');
  });

  it('marks a resuming row with its text and data-resuming, and returns to normal after', async () => {
    let state!: (resuming: boolean) => void;
    const calls: { reply: (s: number, b?: unknown) => void }[] = [];
    const send = vi.fn((_req: SendRequest, onProgress: (n: number) => void, onState?: (r: boolean) => void): Transfer => {
      state = onState!;
      let ok!: (r: { status: number; body: string }) => void;
      const done = new Promise<{ status: number; body: string }>((r) => (ok = r));
      calls.push({ reply: (s, b = {}) => ok({ status: s, body: JSON.stringify(b) }) });
      onProgress(512);
      return { abort: () => ok({ status: -1, body: '' }), done };
    });
    const { container } = await mount(files(), {}, send as unknown as ReturnType<typeof sender>['send']);
    const input = container.querySelector('[data-upload-input]') as HTMLInputElement;
    Object.defineProperty(input, 'files', { value: [new File(['x'.repeat(2048)], 'big.bin')], configurable: true });
    fireEvent.change(input);
    flush();
    const panel = screen.getByRole('region', { name: 'Uploads' });
    const row = () => panel.querySelector('[data-status=uploading]') as HTMLElement;
    expect(row()).not.toHaveAttribute('data-resuming');
    expect(row().querySelector('.qs')).not.toHaveTextContent('Resuming');

    state(true);
    flush();
    expect(row()).toHaveAttribute('data-resuming');
    expect(row().querySelector('.qs')).toHaveTextContent('512 B of 2.0 KB · Resuming…');
    expect(row().querySelector('.qs')).not.toHaveTextContent('left');
    expect(screen.getByRole('button', { name: 'Cancel upload of big.bin' })).toBeInTheDocument();

    state(false);
    flush();
    expect(row()).not.toHaveAttribute('data-resuming');
    expect(row().querySelector('.qs')).not.toHaveTextContent('Resuming');
  });

  async function conflict(can?: Op[]) {
    const { send, calls } = sender();
    const r = await mount(files(), { can }, send);
    const input = r.container.querySelector('[data-upload-input]') as HTMLInputElement;
    Object.defineProperty(input, 'files', { value: [new File(['x'], 'a.txt')], configurable: true });
    fireEvent.change(input);
    flush();
    calls[0].reply(409, { error: 'conflict', message: 'exists' });
    await settle();
    return { ...r, calls };
  }

  it('a 409 asks; Overwrite resends with onConflict=overwrite', async () => {
    const { calls } = await conflict();
    expect(screen.getByRole('alertdialog')).toHaveTextContent('“a.txt” already exists');
    fireEvent.click(screen.getByRole('button', { name: 'Overwrite' }));
    flush();
    expect(calls[1].req).toMatchObject({ name: 'a.txt', onConflict: 'overwrite' });
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('Keep both asks the server to number the copy and shows its name', async () => {
    const { calls } = await conflict();
    fireEvent.click(screen.getByRole('button', { name: 'Keep both' }));
    flush();
    expect(calls[1].req).toMatchObject({ name: 'a.txt', onConflict: 'rename' });
    calls[1].reply(200, entry(D, 'a (1).txt', 'text'));
    await settle();
    expect(screen.getByRole('region', { name: 'Uploads' })).toHaveTextContent('a (1).txt');
  });

  it('Skip, or Escape, sends nothing more', async () => {
    const { calls } = await conflict();
    press('Escape');
    await settle();
    expect(calls).toHaveLength(1);
    expect(screen.getByRole('region', { name: 'Uploads' })).toHaveTextContent('Skipped');
  });

  it('a 409 without delete offers only Skip and Keep both', async () => {
    await conflict(['read', 'upload']);
    const dlg = screen.getByRole('alertdialog');
    expect(dlg).toHaveTextContent('“a.txt” already exists');
    expect(screen.getByRole('button', { name: 'Skip' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Keep both' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Overwrite' })).toBeNull();
    expect(dlg).not.toHaveTextContent('Replace');
  });

  it('a 413 shows the max upload size', async () => {
    const { send, calls } = sender();
    const { container } = await mount(files(), { maxUpload: 1024 * 1024 }, send);
    const input = container.querySelector('[data-upload-input]') as HTMLInputElement;
    Object.defineProperty(input, 'files', { value: [new File(['x'], 'big.bin')], configurable: true });
    fireEvent.change(input);
    flush();
    calls[0].reply(413, { error: 'too_large', message: 'too large' });
    await settle();
    expect(screen.getByRole('region', { name: 'Uploads' })).toHaveTextContent('The upload limit is 1.0 MB');
    expect(toasts().some((t) => t?.includes('The upload limit is 1.0 MB'))).toBe(true);
  });
});

describe('per-operation gating', () => {
  const dragOver = (root: Element) => {
    const ev = new Event('dragenter', { bubbles: true, cancelable: true }) as DragEvent;
    Object.defineProperty(ev, 'dataTransfer', { value: { types: ['Files'], items: [], files: [], dropEffect: 'none' } });
    root.dispatchEvent(ev);
    flush();
  };
  const dropOf = (name: string) => {
    const ev = new Event('drop', { bubbles: true, cancelable: true }) as DragEvent;
    const entry = {
      isFile: true,
      isDirectory: false,
      name,
      file: (ok: (f: File) => void) => ok(new File([name], name)),
    };
    Object.defineProperty(ev, 'dataTransfer', {
      value: { types: ['Files'], items: [{ kind: 'file', webkitGetAsEntry: () => entry }], files: [], dropEffect: 'none' },
    });
    return ev;
  };
  const button = (name: RegExp | string) => screen.queryAllByRole('button', { name })[0] ?? null;

  it('upload only: Upload is there and nothing else is', async () => {
    const { send, calls } = sender();
    const { container } = await mount(files(), { can: ['read', 'upload'] }, send);
    expect(button('Upload')).not.toBeNull();
    expect(button(/New folder/)).toBeNull();
    expect(container.querySelector('[data-upload-input]')).not.toBeNull();

    press('N', { shiftKey: true });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByRole('alertdialog')).toBeNull();
    const row = container.querySelector('[data-path="/d/a.txt"]')!;
    fireEvent.click(row);
    press('F2');
    expect(screen.queryByLabelText('Rename a.txt')).toBeNull();
    press('Delete');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByRole('alertdialog')).toBeNull();
    fireEvent.contextMenu(row, { clientX: 5, clientY: 5 });
    flush();
    expect(menuItems()).toEqual(['Open↵', 'Copy to…', 'Duplicate']);
    closeMenu();

    const root = container.querySelector('[data-browser]')!;
    dragOver(root);
    expect(container.querySelector('[data-drop]')).not.toBeNull();
    root.dispatchEvent(dropOf('x.md'));
    await settle();
    expect(calls.map((c) => c.req.name)).toEqual(['x.md']);
  });

  it('mkdir only: New folder works, and uploads are not offered', async () => {
    const { send, calls } = sender();
    const { container, writes } = await mount(files(), { can: ['read', 'mkdir'] }, send);
    expect(button('Upload')).toBeNull();
    expect(container.querySelector('[data-upload-input]')).toBeNull();
    expect(button(/New folder/)).not.toBeNull();

    const root = container.querySelector('[data-browser]')!;
    dragOver(root);
    expect(container.querySelector('[data-drop]')).toBeNull();
    root.dispatchEvent(dropOf('x.md'));
    await settle();
    expect(calls).toHaveLength(0);

    press('N', { shiftKey: true });
    fireEvent.input(screen.getByLabelText('Folder name'), { target: { value: 'fresh' } });
    flush();
    fireEvent.submit(screen.getByRole('dialog'));
    await settle();
    expect(writes[0]).toMatchObject({ url: '/__serv/api/fs/mkdir', body: { name: 'fresh' } });
  });

  it('rename only: no Delete anywhere', async () => {
    const { container } = await mount(files(), { can: ['read', 'rename'] });
    expect(button('Upload')).toBeNull();
    expect(button(/New folder/)).toBeNull();
    const row = container.querySelector('[data-path="/d/b.txt"]')!;

    fireEvent.contextMenu(row, { clientX: 5, clientY: 5 });
    flush();
    expect(menuItems()).toEqual(['Open↵', 'RenameF2', 'Move to…Shift+M', 'Copy to…']);
    closeMenu();
    press('Delete');
    press('Backspace', { metaKey: true });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByRole('alertdialog')).toBeNull();
    press('F2');
    expect(screen.getByLabelText(/^Rename /)).toBeInTheDocument();
  });

  it('delete only: no Rename anywhere', async () => {
    const { container } = await mount(files(), { can: ['read', 'delete'] });
    expect(button('Upload')).toBeNull();
    expect(button(/New folder/)).toBeNull();
    const row = container.querySelector('[data-path="/d/b.txt"]')!;

    fireEvent.contextMenu(row, { clientX: 5, clientY: 5 });
    flush();
    // Moving takes `read` and `delete` too.
    expect(menuItems()).toEqual(['Open↵', 'Move to…Shift+M', 'Copy to…', 'DeleteDel']);
    closeMenu();
    press('F2');
    expect(screen.queryByLabelText(/^Rename /)).toBeNull();
    press('Delete');
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
  });

  it('read only inside a writable server shows no write controls', async () => {
    const { container } = await mount(files(), { can: ['read'] });
    openMenu(container, '/d/b.txt');
    // Copy to… only reads here: the destination may allow it.
    expect(menuItems()).toEqual(['Open↵', 'Copy to…']);
    expect(button('Upload')).toBeNull();
    expect(button(/New folder/)).toBeNull();
  });
});

describe('drops while the folder changes', () => {
  const drop = (...names: string[]) => {
    const ev = new Event('drop', { bubbles: true, cancelable: true }) as DragEvent;
    const items = names.map((name) => ({
      kind: 'file',
      webkitGetAsEntry: () => ({
        isFile: true,
        isDirectory: false,
        name,
        file: (ok: (f: File) => void) => ok(new File([name], name)),
      }),
    }));
    Object.defineProperty(ev, 'dataTransfer', { value: { types: ['Files'], items, files: [], dropEffect: 'none' } });
    return ev;
  };
  const enter = () => {
    const ev = new Event('dragenter', { bubbles: true, cancelable: true }) as DragEvent;
    Object.defineProperty(ev, 'dataTransfer', { value: { types: ['Files'], items: [], files: [], dropEffect: 'none' } });
    return ev;
  };
  /** Makes listing `/d/sub/` hang until `release` is called. */
  function hangSub() {
    const real = globalThis.fetch;
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        if (String(input).includes('/__serv/api/list') && decodeURIComponent(String(input)).includes('/d/sub/')) await gate;
        return real(input, init);
      }),
    );
    return release;
  }

  it('keeps the write controls and accepts a drop while the next folder loads', async () => {
    const { send, calls } = sender();
    const { container } = await mount(files(), {}, send);
    hangSub();
    navigate(browseUrl('/d/sub/'));
    await settle();
    expect(container.querySelector('[data-upload-input]')).not.toBeNull();
    expect(screen.queryAllByRole('button', { name: 'Upload' }).length).toBeGreaterThan(0);
    const root = container.querySelector('[data-browser]')!;
    const over = enter();
    root.dispatchEvent(over);
    expect(over.defaultPrevented).toBe(true);
    const d = drop('x.md');
    root.dispatchEvent(d);
    expect(d.defaultPrevented).toBe(true);
    await settle();
    expect(calls.map((c) => [c.req.dir, c.req.name])).toEqual([['/d/sub/', 'x.md']]);
  });

  it('cancels a file drop on an error page and says why', async () => {
    const { send, calls } = sender();
    const { container } = await mount(files(), {}, send);
    navigate(browseUrl('/d/missing/'));
    await settle();
    expect(container.querySelector('[data-upload-input]')).toBeNull();
    const root = container.querySelector('[data-browser]')!;
    const over = enter();
    root.dispatchEvent(over);
    expect(over.defaultPrevented).toBe(true);
    flush();
    expect(container.querySelector('[data-drop]')).toBeNull();
    const d = drop('x.md');
    root.dispatchEvent(d);
    expect(d.defaultPrevented).toBe(true);
    await settle();
    expect(calls).toHaveLength(0);
    expect(toasts().some((t) => t?.includes('not allowed'))).toBe(true);
  });

  it('uploads into the folder it was dropped on, even after navigating away', async () => {
    const { send, calls } = sender();
    const { container } = await mount(files(), {}, send);
    const root = container.querySelector('[data-browser]')!;
    root.dispatchEvent(drop('x.md'));
    navigate(browseUrl('/d/missing/'));
    await settle();
    expect(calls.map((c) => [c.req.dir, c.req.name])).toEqual([['/d/', 'x.md']]);
  });

  it('offers Overwrite by the upload folder, not the folder on screen', async () => {
    const { send, calls } = sender();
    const { container } = await mount(files(), {}, send);
    const root = container.querySelector('[data-browser]')!;
    root.dispatchEvent(drop('x.md'));
    await settle();
    navigate(browseUrl('/d/missing/'));
    await settle();
    calls[0].reply(409, { error: 'exists', message: 'exists' });
    await settle();
    expect(screen.getByRole('button', { name: /Overwrite/ })).toBeInTheDocument();
  });
});

describe('repeated upload errors', () => {
  it('toasts once per batch for the same message', async () => {
    const { send, calls } = sender();
    const { container } = await mount(files(), { can: ['read', 'upload'] }, send);
    const ev = new Event('drop', { bubbles: true, cancelable: true }) as DragEvent;
    const file = (name: string) => ({
      isFile: true,
      isDirectory: false,
      name,
      file: (ok: (f: File) => void) => ok(new File([name], name)),
    });
    const dir = {
      isFile: false,
      isDirectory: true,
      name: 'trip',
      createReader: () => {
        let done = false;
        return { readEntries: (ok: (l: unknown[]) => void) => ok(done ? [] : ((done = true), [file('a'), file('b'), file('c')])) };
      },
    };
    Object.defineProperty(ev, 'dataTransfer', {
      value: { types: ['Files'], items: [{ kind: 'file', webkitGetAsEntry: () => dir }], files: [], dropEffect: 'none' },
    });
    container.querySelector('[data-browser]')!.dispatchEvent(ev);
    await settle();
    expect(calls).toHaveLength(3);
    for (const c of calls) c.reply(403, { error: 'forbidden', message: 'needs a new folder, mkdir is not allowed' });
    await settle();
    expect(toasts().filter((t) => t?.includes('mkdir is not allowed'))).toHaveLength(1);
    expect(screen.getByRole('region', { name: 'Uploads' }).querySelectorAll('[data-status=failed]')).toHaveLength(3);
  });
});

// ---- several at once ----

const selectedRows = (c: HTMLElement) =>
  [...c.querySelectorAll('[role=option][aria-selected=true]')].map((r) => r.getAttribute('data-path'));
const pick = (...paths: string[]) => {
  setPicked(paths);
  flush();
};
const rightClick = (c: HTMLElement, p: string) => {
  fireEvent.contextMenu(c.querySelector(`[data-path="${p}"]`)!);
  flush();
};
const click = (el: Element) => {
  fireEvent.click(el);
  flush();
};
const listCalls = (fn: { mock: { calls: unknown[][] } }) => fn.mock.calls.filter((c) => String(c[0]).startsWith('/__serv/api/list')).length;
const THREE = ['/d/a.txt', '/d/b.txt', '/d/sub/'];
const many = (n: number) => Array.from({ length: n }, (_, i) => entry(D, `f${String(i).padStart(3, '0')}.txt`, 'text', { size: 1 }));
/** Holds every delete until the returned function runs. */
const hold = (state: { gate: Promise<void> | null }) => {
  let release!: () => void;
  state.gate = new Promise<void>((r) => (release = r));
  return release;
};
const pastTheDelay = async () => {
  await new Promise((r) => setTimeout(r, 450));
  flush();
};

describe('batch delete', () => {
  it('asks once, sends one request per entry, refreshes once and selects a neighbour', async () => {
    const { container, writes, fn } = await mount();
    pick(...THREE);
    press('Delete');
    await settle();
    const d = screen.getByRole('alertdialog', { name: 'Delete 3 items' });
    expect(d).toHaveTextContent('Delete 3 items permanently?');
    expect(d).toHaveTextContent("This can't be undone.");
    expect([...d.querySelectorAll('.dl-nm')].map((x) => x.textContent)).toEqual(['sub', 'a.txt', 'b.txt']);
    // 10 + 20 bytes of files and the folder's 5 MB and 12 files.
    expect(d.querySelector('.dl-total')).toHaveTextContent('5.0 MB · 14 files');
    const before = listCalls(fn);
    click(screen.getByRole('button', { name: 'Delete permanently' }));
    await settle();
    expect(writes.map((w) => w.body)).toEqual([
      { path: '/d/sub/', recursive: true },
      { path: '/d/a.txt', recursive: false },
      { path: '/d/b.txt', recursive: false },
    ]);
    expect(listCalls(fn) - before).toBe(1);
    expect(toasts().some((t) => t?.includes('Deleted 3 items'))).toBe(true);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(container.querySelector('.scrim')).toBeNull();
    expect(selectedRows(container)).toEqual(['/d/c.txt']);
    expect(browserHandle()!.selection().map((e) => e.path)).toEqual(['/d/c.txt']);
  });

  it('says the trash when it is on, and every request says so too', async () => {
    const { writes } = await mount(files(), { trashExpiry: 30 * 86400 });
    pick(...THREE);
    press('Backspace', { metaKey: true });
    await settle();
    const d = screen.getByRole('alertdialog');
    expect(d).toHaveTextContent('Delete 3 items?');
    expect(d).toHaveTextContent('They go to the trash.');
    click(screen.getByRole('button', { name: 'Move to trash' }));
    await settle();
    expect(writes).toHaveLength(3);
    expect(writes.every((w) => w.body.trash === true)).toBe(true);
  });

  it('reports what failed and leaves it selected', async () => {
    const { container, state, writes } = await mount();
    state.refuse['/d/b.txt'] = 'the file is busy';
    pick(...THREE);
    press('Delete');
    await settle();
    click(screen.getByRole('button', { name: 'Delete permanently' }));
    await settle();
    expect(writes).toHaveLength(3);
    const report = screen.getByRole('alertdialog', { name: 'Deleted 2 of 3' });
    expect(report.querySelector('.dl-fails')).toHaveTextContent('b.txt' + 'the file is busy');
    expect(report).toHaveTextContent('It is still selected.');
    expect(report).not.toHaveTextContent('not run');
    expect(selectedRows(container)).toEqual(['/d/b.txt']);
    expect(toasts().some((t) => t?.includes('Deleted 2 '))).toBe(false);
    press('Escape');
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(selectedRows(container)).toEqual(['/d/b.txt']);
  });

  it.each([
    { gone: ['/d/b.txt'], says: false, left: ['/d/c.txt'] },
    { gone: ['/d/a.txt'], says: true, left: ['/d/b.txt'] },
  ])('says they are still selected only when some are ($gone left the folder)', async ({ gone, says, left }) => {
    const { container, state } = await mount();
    const release = hold(state);
    state.refuse['/d/b.txt'] = 'no such file';
    if (says) state.refuse['/d/a.txt'] = 'no such file';
    pick('/d/a.txt', '/d/b.txt');
    press('Delete');
    await settle();
    click(screen.getByRole('button', { name: 'Delete permanently' }));
    await settle();
    // Removed by someone else while the batch ran.
    state.entries = state.entries.filter((e) => !gone.includes(e.path));
    release();
    await settle();
    const report = screen.getByRole('alertdialog', { name: /^Deleted / });
    if (says) expect(report).toHaveTextContent('still selected');
    else expect(report).not.toHaveTextContent('still selected');
    expect(selectedRows(container)).toEqual(left);
  });

  it('a trash refusal rechecks the server, so the next dialog says it is permanent', async () => {
    const { state } = await mount(files(), { trashExpiry: 86400 });
    state.refuse['/d/a.txt'] = 'the trash is off';
    pick('/d/a.txt', '/d/b.txt');
    press('Delete');
    await settle();
    state.info.trashExpiry = null;
    click(screen.getByRole('button', { name: 'Move to trash' }));
    await settle();
    click(screen.getByRole('button', { name: 'Close' }));
    pick('/d/a.txt', '/d/c.txt');
    press('Delete');
    await settle();
    expect(screen.getByRole('alertdialog')).toHaveTextContent('permanently?');
  });

  it('shows progress after a moment, and Stop leaves what never started selected', async () => {
    const { container, state, writes } = await mount(many(7));
    const release = hold(state);
    press('a', { ctrlKey: true });
    press('Delete');
    await settle();
    click(screen.getByRole('button', { name: 'Delete permanently' }));
    await settle();
    // Too soon to show anything, but the page is already held.
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(container.querySelector('.scrim [data-quiet]')).not.toBeNull();
    press('Escape');
    press('j');
    press('Delete');
    // Tab can still reach a button behind the scrim.
    click(within(screen.getByRole('toolbar', { name: 'Selection' })).getByRole('button', { name: 'Delete' }));
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(selectedRows(container)).toHaveLength(7);
    await pastTheDelay();
    const progress = screen.getByRole('dialog', { name: 'Deleting 0 of 7…' });
    press('Escape');
    fireEvent.mouseDown(progress.parentElement!);
    flush();
    expect(progress).toBeInTheDocument();
    expect(writes).toHaveLength(4);
    click(screen.getByRole('button', { name: 'Stop' }));
    expect(screen.getByRole('button', { name: 'Stopping…' })).toBeDisabled();
    release();
    await settle();
    expect(writes).toHaveLength(4);
    const report = screen.getByRole('alertdialog', { name: 'Deleted 4 of 7' });
    expect(report).toHaveTextContent('3 not run');
    expect(report).toHaveTextContent('They are still selected.');
    expect(report.querySelector('.dl-fails')).toBeNull();
    expect(selectedRows(container)).toEqual(['/d/f004.txt', '/d/f005.txt', '/d/f006.txt']);
  });

  it('claims no selection when the folder changed while it ran', async () => {
    const { state } = await mount();
    const release = hold(state);
    state.refuse['/d/a.txt'] = 'no';
    pick('/d/a.txt', '/d/b.txt');
    press('Delete');
    await settle();
    click(screen.getByRole('button', { name: 'Delete permanently' }));
    await settle();
    go('/');
    await settle();
    release();
    await settle();
    const report = screen.getByRole('alertdialog', { name: 'Deleted 1 of 2' });
    expect(report).not.toHaveTextContent('still selected');
  });

  it('names 100 entries, then counts the rest', async () => {
    await mount(many(103));
    press('a', { ctrlKey: true });
    press('Delete');
    await settle();
    const d = screen.getByRole('alertdialog', { name: 'Delete 103 items' });
    expect(d.querySelectorAll('.dl-nm')).toHaveLength(100);
    expect(d.querySelector('.dl-more')).toHaveTextContent('and 3 more');
    expect(d.querySelector('.dl-total')).toHaveTextContent('103 B · 103 files');
  });

  it('asks for no folder size past 50 folders, and gives a lower bound', async () => {
    const dirs = Array.from({ length: 51 }, (_, i) => entry(D, `d${i}`, 'directory'));
    const { fn } = await mount([...dirs, entry(D, 'a.txt', 'text', { size: 10 })]);
    const asked = () => fn.mock.calls.filter((c) => String(c[0]).startsWith('/__serv/api/size')).length;
    press('a', { ctrlKey: true });
    await settle();
    const before = asked();
    press('Delete');
    await settle();
    expect(asked()).toBe(before);
    expect(screen.getByRole('alertdialog').querySelector('.dl-total')).toHaveTextContent('≥ 10 B');
    expect(screen.getByRole('button', { name: 'Delete permanently' })).not.toBeDisabled();
  });

  it('F2 does nothing with two selected', async () => {
    const { container } = await mount();
    pick('/d/a.txt', '/d/b.txt');
    press('F2');
    expect(container.querySelector('.ren')).toBeNull();
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});

describe("a row's ⋯ menu", () => {
  const ALL = ['/d/a.txt', '/d/b.txt', '/d/c.txt'];
  /** A whole press, as a pointer of this type sends it. */
  const tap = (el: Element, pointerType: 'mouse' | 'touch') => {
    fireEvent.pointerDown(el, { pointerType, pointerId: 1 });
    fireEvent.pointerUp(el, { pointerType, pointerId: 1 });
    click(el);
  };

  it.each(['mouse', 'touch'] as const)('keeps a selection it is inside when pressed with a %s', async (pointer) => {
    const { container } = await mount();
    pick(...ALL);
    tap(more(container, '/d/c.txt'), pointer);
    expect(screen.getByRole('menu', { name: 'Actions for 3 items' })).toBeInTheDocument();
    expect(selectedRows(container)).toEqual(ALL);
  });

  it('takes no long press', async () => {
    const { container } = await mount();
    pick('/d/a.txt', '/d/b.txt');
    const button = more(container, '/d/c.txt');
    vi.useFakeTimers();
    fireEvent.pointerDown(button, { pointerType: 'touch', pointerId: 1, clientX: 5, clientY: 5 });
    vi.advanceTimersByTime(600);
    flush();
    // Android's own event for a held finger.
    fireEvent.contextMenu(button, { clientX: 5, clientY: 5 });
    flush();
    vi.useRealTimers();
    expect(selectedRows(container)).toEqual(['/d/a.txt', '/d/b.txt']);
    expect(screen.queryByRole('menu')).toBeNull();
  });

  // The entry can stop being the only one selected while its dialog or its name field is open.
  it('deleting one keeps the other picked entries selected', async () => {
    const { container, writes } = await mount();
    choose(container, '/d/c.txt', /^Delete/);
    pick(...ALL);
    click(screen.getByRole('button', { name: 'Delete permanently' }));
    await settle();
    expect(writes.map((w) => w.body.path)).toEqual(['/d/c.txt']);
    expect(selectedRows(container)).toEqual(['/d/a.txt', '/d/b.txt']);
  });

  it('deleting an unselected entry keeps the one selected', async () => {
    const { container } = await mount();
    choose(container, '/d/c.txt', /^Delete/);
    select(D, '/d/a.txt');
    flush();
    click(screen.getByRole('button', { name: 'Delete permanently' }));
    await settle();
    expect(selectedRows(container)).toEqual(['/d/a.txt']);
  });

  it.each([
    ['a picked entry keeps the rest, and the new name', '/d/c.txt', ['/d/a.txt', '/d/b.txt', '/d/z.txt']],
    ['another entry keeps the picked ones', '/d/sub/', ALL],
  ])('renaming %s', async (_, path, left) => {
    const { container } = await mount();
    choose(container, path, /Rename/);
    pick(...ALL);
    const input = container.querySelector('.ren input') as HTMLInputElement;
    input.value = path.endsWith('/') ? 'other' : 'z.txt';
    fireEvent.keyDown(input, { key: 'Enter' });
    await settle();
    expect(selectedRows(container)).toEqual(left);
  });
});

describe('what a delete makes stale', () => {
  const sizeCalls = (fn: { mock: { calls: unknown[][] } }, p: string) =>
    fn.mock.calls.filter((c) => String(c[0]) === `/__serv/api/size?path=${p}`).length;
  const confirm = async () => {
    await settle();
    click(screen.getByRole('button', { name: 'Delete permanently' }));
    await settle();
  };

  it.each([
    ['one entry', ['/d/sub/']],
    ['several entries', ['/d/sub/', '/d/a.txt']],
  ])("forgets the sizes of the folder, the ones above it and the deleted ones, for %s", async (_, paths) => {
    const forget = vi.spyOn(sizes, 'forget');
    const { fn } = await mount();
    pick(...paths);
    press('Delete');
    await settle();
    // The dialog asks for the folder's size itself.
    const asked = sizeCalls(fn, '/d/sub/');
    await confirm();
    expect(forget).toHaveBeenCalledOnce();
    expect([...forget.mock.calls[0][0]].sort()).toEqual(['/', '/d/', '/d/sub/']);
    // Its row was gone by then, so the folder that no longer exists isn't measured again.
    expect(sizeCalls(fn, '/d/sub/')).toBe(asked);
  });

  it.each([
    ['one folder', ['/d/sub/']],
    ['a folder among several', ['/d/sub/', '/d/a.txt']],
  ])('drops the listings and measures again when %s fails partway', async (_, paths) => {
    const { state, fn } = await mount();
    state.refuse['/d/sub/'] = 'a file is busy';
    listings.set('/d/sub/', false, listing('/d/sub/', []));
    pick(...paths);
    press('Delete');
    await settle();
    const asked = sizeCalls(fn, '/d/sub/');
    await confirm();
    expect(listings.get('/d/sub/')).toBeUndefined();
    expect(sizeCalls(fn, '/d/sub/')).toBe(asked + 1);
  });

  it('keeps the other listings when only files were tried', async () => {
    await mount();
    listings.set('/d/sub/', false, listing('/d/sub/', []));
    pick('/d/a.txt', '/d/b.txt');
    press('Delete');
    await confirm();
    expect(listings.get('/d/sub/')).toBeDefined();
  });
});

describe('batch menu', () => {
  const items = () => screen.getAllByRole('menuitem').map((b) => b.textContent);
  /** The items of the submenu that opens from this one. */
  const submenu = (name: string) => {
    click(screen.getByRole('menuitem', { name }));
    return within(screen.getByRole('menu', { name }))
      .getAllByRole('menuitem')
      .map((b) => b.textContent);
  };

  it('lists the batch actions on one of several selected entries', async () => {
    const { container } = await mount();
    pick(...THREE);
    rightClick(container, '/d/a.txt');
    const menu = screen.getByRole('menu', { name: 'Actions for 3 items' });
    expect(items()).toEqual(['Download', 'Copy command', 'Move to…Shift+M', 'DeleteDel']);
    expect(menu.querySelector('.msep')!.nextElementSibling).toHaveTextContent('Delete');
    expect(selectedRows(container)).toEqual(['/d/sub/', '/d/a.txt', '/d/b.txt']);
    expect(submenu('Copy command')).toEqual(['curl.zip', 'curl.tar', 'curl.tar.gz', 'wgetrecursive']);
    expect(submenu('Download')).toEqual(['Zip.zip', 'Tar.tar', 'Gzipped tar.tar.gz']);
    click(screen.getByRole('menuitem', { name: /^Delete/ }));
    await settle();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(screen.getByRole('alertdialog', { name: 'Delete 3 items' })).toBeInTheDocument();
  });

  it('downloads the selection in the format picked from the submenu', async () => {
    const { container } = await mount();
    const clicked: string[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
      clicked.push(this.getAttribute('href')!);
    });
    pick(...THREE);
    rightClick(container, '/d/a.txt');
    submenu('Download');
    click(screen.getByRole('menuitem', { name: /^Tar/ }));
    expect(screen.queryByRole('menu')).toBeNull();
    expect(clicked).toEqual([expect.stringContaining('format=tar&')]);
  });

  it('opens the move dialog from the menu and from the bar', async () => {
    const { container } = await mount();
    pick(...THREE);
    rightClick(container, '/d/a.txt');
    click(screen.getByRole('menuitem', { name: /^Move to/ }));
    await settle();
    expect(screen.getByRole('dialog', { name: 'Move 3 items' })).toBeInTheDocument();
    press('Escape');
    click(within(screen.getByRole('toolbar', { name: 'Selection' })).getByRole('button', { name: 'Move to…' }));
    await settle();
    expect(screen.getByRole('dialog', { name: 'Move 3 items' })).toBeInTheDocument();
  });

  it("shows the entry's own menu outside the selection, and selects it alone", async () => {
    const { container } = await mount();
    pick(...THREE);
    rightClick(container, '/d/c.txt');
    expect(screen.getByRole('menu', { name: 'Actions for c.txt' })).toBeInTheDocument();
    expect(menuItems()).toEqual(ALL_ITEMS);
    expect(selectedRows(container)).toEqual(['/d/c.txt']);
  });

  const READ_ONLY = ['Download', 'Copy command'];

  it('runs the same from the keys, with one and with several selected', async () => {
    await mount();
    pick('/d/a.txt', '/d/b.txt');
    press('F2');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByLabelText(/^Rename /)).toBeNull();
    press('M', { shiftKey: true });
    await settle();
    expect(screen.getByRole('dialog', { name: 'Move 2 items' })).toBeInTheDocument();
    press('Escape');
    press('Backspace', { metaKey: true });
    await settle();
    expect(screen.getByRole('alertdialog', { name: 'Delete 2 items' })).toBeInTheDocument();
  });
  it.each<[Op[], string[]]>([
    [['read', 'upload'], READ_ONLY],
    [['read', 'delete'], [...READ_ONLY, 'Move to…', 'Delete']],
    [['read', 'rename'], [...READ_ONLY, 'Move to…']],
    [['delete'], ['Delete']],
  ])('with %j the bar has %j', async (can, labels) => {
    await mount(files(), { can });
    pick(...THREE);
    const bar = screen.getByRole('toolbar', { name: 'Selection' });
    expect([...bar.querySelectorAll('[data-action]')].map((b) => b.getAttribute('aria-label'))).toEqual(labels);
  });
});

describe('the top level of several served folders', () => {
  const V = '/Videos/';
  /** `/Videos/` takes every write and `/` none. A listing of `/` waits for `release`. */
  async function served() {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const base = stubServer({
      info: { ...MULTI_INFO, writable: true },
      lists: {
        '/': listing('/', [entry('/', 'Videos', 'directory')]),
        [V]: listing(V, [entry(V, 'a.mp4', 'video')], ALL_OPS),
      },
    });
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const u = new URL(String(input), 'http://x');
        if (u.pathname === '/__serv/api/list' && u.searchParams.get('path') === '/') await gate;
        return base(input, init);
      }),
    );
    go(V);
    const r = render(() => (
      <div class="app">
        <Browser />
        <WriteLayer />
        <ToastHost />
      </div>
    ));
    await settle();
    return { ...r, release };
  }
  const controls = () =>
    [...document.querySelectorAll('[data-write] button, [data-upload-input], [draggable=true]')].length;

  it('shows no write controls, while it loads or after', async () => {
    const { container, release } = await served();
    expect(controls()).toBeGreaterThan(0);
    navigate(browseUrl('/'));
    await settle();
    // Nothing is left over from the root while the top level loads.
    expect(container.querySelector('[data-state=loading]')).not.toBeNull();
    expect(controls()).toBe(0);
    expect(browserHandle()!.can()).toEqual([]);
    release();
    await settle();
    expect(container.querySelector('[data-path="/Videos/"]')).not.toBeNull();
    expect(controls()).toBe(0);
    expect(browserHandle()!.can()).toEqual(['read']);
    press('N', { shiftKey: true });
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});
