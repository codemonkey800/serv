import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CopyFailure, Entry, Info, Op } from '../api/types';
import { Browser } from '../browser';
import { select, selection, setPicked } from '../browser/selection';
import { sizes } from '../browser/sizes';
import { entry, fakeLayout, go, INFO, listing, MULTI_INFO, press, resetAll, settle, stubServer } from '../browser/testutil';
import { dismissToast, ToastHost, toastItems } from '../lib/toast';
import { WriteLayer } from '.';
import { PROGRESS_DELAY_MS } from './BatchProgress';
import type { SendRequest, Transfer } from './uploads';

const D = '/d/';
const ALL: Op[] = ['read', 'upload', 'mkdir', 'rename', 'delete', 'edit'];
let restoreLayout: () => void;
beforeEach(() => {
  resetAll();
  restoreLayout = fakeLayout();
});
afterEach(() => {
  if (vi.isFakeTimers()) {
    vi.runOnlyPendingTimers();
    vi.useRealTimers();
  }
  // The toast store outlives the page.
  toastItems().forEach((t) => dismissToast(t.id));
  flush();
  restoreLayout();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const json = (b: unknown, status = 200) =>
  new Response(JSON.stringify(b), { status, headers: { 'Content-Type': 'application/json' } });

interface Call {
  url: string;
  headers: Record<string, string>;
  body: Record<string, unknown>;
  signal: AbortSignal;
}

interface Options {
  can?: Record<string, Op[]>;
  defaultCan?: Op[];
  info?: Info;
  /** The folders, in place of the usual ones. */
  dirs?: Record<string, Entry[]>;
}

/** A fake server with a few folders. `/fs/copy` adds to them, unless `answer` says otherwise. */
function world(opts: Options) {
  const dirs: Record<string, Entry[]> = opts.dirs ?? {
    '/': [entry('/', 'd', 'directory'), entry('/', 'top', 'directory')],
    '/d/': [
      entry(D, 'a.txt', 'text', { size: 10 }),
      entry(D, 'b.txt', 'text', { size: 20 }),
      entry(D, 'link', 'text', { isSymlink: true }),
      entry(D, 'sub', 'directory'),
    ],
    '/d/sub/': [entry('/d/sub/', 'x.txt', 'text')],
    '/top/': [],
  };
  const state = {
    /** While set, the next copy answers with this and changes nothing. */
    answer: null as null | { status: number; body: unknown },
    /** While set, a copy waits for it, and rejects when aborted first. */
    gate: null as null | Promise<void>,
    failed: [] as CopyFailure[],
    stopped: false,
  };
  const lists: Parameters<typeof stubServer>[0]['lists'] = {};
  const sync = () => {
    for (const d of Object.keys(dirs)) lists[d] = listing(d, dirs[d], opts.can?.[d] ?? opts.defaultCan ?? ALL);
  };
  sync();
  const base = stubServer({ info: { ...(opts.info ?? INFO), writable: true }, lists });
  const writes: Call[] = [];
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (!url.startsWith('/__serv/api/fs/')) {
      sync();
      return base(input, init);
    }
    const body = JSON.parse(String(init!.body)) as Record<string, unknown>;
    const signal = init!.signal!;
    writes.push({ url, headers: { ...(init!.headers as Record<string, string>) }, body, signal });
    if (state.gate) {
      await Promise.race([
        state.gate,
        new Promise((_, no) => signal?.addEventListener('abort', () => no(new DOMException('aborted', 'AbortError')))),
      ]);
    }
    if (state.answer) {
      const a = state.answer;
      state.answer = null;
      return json(a.body, a.status);
    }
    const path = decodeURIComponent(String(body.path));
    const dest = decodeURIComponent(String(body.dest));
    const src = Object.values(dirs)
      .flat()
      .find((e) => e.path === path)!;
    let name = src.name;
    const taken = () => dirs[dest].some((e) => e.name === name);
    if (body.onConflict === 'rename') {
      const dot = src.isDir ? -1 : src.name.lastIndexOf('.');
      const [stem, ext] = dot > 0 ? [src.name.slice(0, dot), src.name.slice(dot)] : [src.name, ''];
      for (let n = 1; taken(); n++) name = `${stem} (${n})${ext}`;
    } else if (taken()) return json({ error: 'conflict', message: 'the name is taken in the destination' }, 409);
    const made = entry(dest, name, src.kind, { size: src.size });
    dirs[dest] = [...dirs[dest], made];
    if (made.isDir) dirs[made.path] = [];
    const partial = state.failed.length > 0 || state.stopped;
    return json(
      { entry: made, copied: { files: 1, folders: 0 }, failed: state.failed, stopped: state.stopped },
      partial ? 207 : 200,
    );
  });
  vi.stubGlobal('fetch', fn);
  return { dirs, state, writes };
}

/** A manual upload sender, so tests answer each request. */
function sender() {
  const calls: { req: SendRequest; reply: (s: number, b?: unknown) => void }[] = [];
  const send = vi.fn((req: SendRequest): Transfer => {
    let ok!: (r: { status: number; body: string }) => void;
    const done = new Promise<{ status: number; body: string }>((r) => (ok = r));
    calls.push({ req, reply: (s, b = {}) => ok({ status: s, body: JSON.stringify(b) }) });
    return { abort: () => ok({ status: -1, body: '' }), done };
  });
  return { send, calls };
}

async function mount(opts: Options = {}, at = D) {
  const w = world(opts);
  const { send, calls } = sender();
  go(at);
  const r = render(() => (
    <div class="app">
      <Browser />
      <WriteLayer send={send} />
      <ToastHost />
    </div>
  ));
  await settle();
  return { ...r, ...w, uploads: calls };
}

const toasts = () => [...document.querySelectorAll('.toast')].map((t) => (t.textContent ?? '').replace(/×$/, ''));
const openMenu = (c: HTMLElement, p: string) => {
  fireEvent.contextMenu(c.querySelector(`[data-path="${p}"]`)!, { clientX: 5, clientY: 5 });
  flush();
};
/** Right-clicks the empty part of the listing, which opens the folder's menu. */
const openFolderMenu = (c: HTMLElement) => {
  fireEvent.contextMenu(c.querySelector('[data-browser] .scroll')!, { clientX: 5, clientY: 5 });
  flush();
};
const pick = (id: string) => {
  fireEvent.click(document.querySelector(`.menu [data-action="${id}"]`)!);
  flush();
};
const choose = (c: HTMLElement, p: string, id: string) => {
  openMenu(c, p);
  pick(id);
};
/** The ids in the open menu that are among `of`, in menu order. Closes it. */
const offered = (of: readonly string[]) => {
  const ids = [...document.querySelectorAll<HTMLElement>('.menu [data-action]')]
    .map((b) => b.dataset.action!)
    .filter((id) => of.includes(id));
  if (document.querySelector('.menu')) {
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    flush();
  }
  return ids;
};
const CHANGE = ['upload-here', 'rename', 'move', 'copy-to', 'duplicate', 'delete'];
const NEW = ['new-folder', 'new-file', 'new-paste', 'upload'];
const offeredFor = (c: HTMLElement, p: string) => {
  openMenu(c, p);
  return offered(CHANGE);
};

const dlg = () => screen.getByRole('dialog', { name: /^Copy / });
const copyHere = () => screen.getByRole('button', { name: 'Copy here' }) as HTMLButtonElement;
const hint = () => dlg().querySelector('.hint')!.textContent;
const enter = async (name: string) => {
  const row = [...dlg().querySelectorAll<HTMLButtonElement>('.mv-list button:not(.mv-up)')].find(
    (b) => b.textContent === name,
  )!;
  fireEvent.click(row);
  await settle();
};
const up = async () => {
  fireEvent.click(dlg().querySelector('.mv-up')!);
  await settle();
};
const click = async (name: string) => {
  fireEvent.click(screen.getByRole('button', { name }));
  await settle();
};
const deferred = () => {
  let release!: () => void;
  const gate = new Promise<void>((ok) => (release = ok));
  return { gate, release };
};

describe('which entries get the copy actions', () => {
  it('lists the change group in order for a file and a folder, with Delete apart', async () => {
    const { container } = await mount();
    expect(offeredFor(container, '/d/a.txt')).toEqual(['rename', 'move', 'copy-to', 'duplicate', 'delete']);
    expect(offeredFor(container, '/d/sub/')).toEqual(['upload-here', 'rename', 'move', 'copy-to', 'duplicate', 'delete']);
    openMenu(container, '/d/sub/');
    const rows = [...document.querySelector('.menu')!.children].map((e) =>
      e.classList.contains('msep') ? '---' : e.querySelector('.mi-l')!.textContent,
    );
    expect(rows.slice(rows.indexOf('Upload here…') - 1)).toEqual([
      '---',
      'Upload here…',
      'Rename',
      'Move to…',
      'Copy to…',
      'Duplicate',
      '---',
      'Delete',
    ]);
  });

  it('offers neither Copy to… nor Duplicate for a symlink', async () => {
    const { container } = await mount();
    expect(offeredFor(container, '/d/link')).toEqual(['rename', 'move', 'delete']);
  });

  it('offers neither with several selected', async () => {
    const { container } = await mount();
    setPicked(['/d/a.txt', '/d/b.txt']);
    flush();
    openMenu(container, '/d/a.txt');
    expect(screen.getByRole('menu', { name: 'Actions for 2 items' })).toBeInTheDocument();
    expect(offered(CHANGE)).toEqual(['move', 'delete']);
  });

  it('Duplicate needs upload for a file and mkdir for a folder; Copy to… needs only read here', async () => {
    const a = await mount({ defaultCan: ['read', 'upload'] });
    expect(offeredFor(a.container, '/d/a.txt')).toEqual(['copy-to', 'duplicate']);
    expect(offeredFor(a.container, '/d/sub/')).toEqual(['upload-here', 'copy-to']);
    a.unmount();
    resetAll();
    const b = await mount({ defaultCan: ['read', 'mkdir'] });
    expect(offeredFor(b.container, '/d/a.txt')).toEqual(['copy-to']);
    expect(offeredFor(b.container, '/d/sub/')).toEqual(['copy-to', 'duplicate']);
  });
});

describe('Copy to…', () => {
  async function openCopy(p: string, opts: Options = {}) {
    const r = await mount(opts);
    choose(r.container, p, 'copy-to');
    await settle();
    return r;
  }

  it('opens in the entry’s own folder, where Copy here is off', async () => {
    await openCopy('/d/a.txt');
    expect(screen.getByRole('heading', { name: 'Copy “a.txt”' })).toBeInTheDocument();
    expect(dlg().querySelector('p')!.textContent).toBe('Copy it to /d/');
    expect(copyHere()).toBeDisabled();
    expect(hint()).toBe("It's already in this folder. Use Duplicate for a copy here.");
  });

  it('turns Copy here off for a taken name', async () => {
    const r = await mount();
    r.dirs['/top/'] = [entry('/top/', 'a.txt')];
    choose(r.container, '/d/a.txt', 'copy-to');
    await settle();
    await up();
    await enter('top');
    expect(copyHere()).toBeDisabled();
    expect(hint()).toBe('An item named “a.txt” already exists here.');
  });

  it.each([
    ['/d/a.txt', ['read', 'mkdir'] as Op[], false],
    ['/d/a.txt', ['read', 'upload'] as Op[], true],
    ['/d/sub/', ['read', 'upload'] as Op[], false],
    ['/d/sub/', ['read', 'mkdir'] as Op[], true],
  ])('judges the destination of %s with %j', async (p, can, on) => {
    await openCopy(p, { can: { '/top/': can } });
    await up();
    await enter('top');
    expect(copyHere().disabled).toBe(!on);
    expect(hint()).toBe(on ? '' : "Copying into this folder isn't allowed.");
  });

  it('cannot open a folder that is copied', async () => {
    await openCopy('/d/sub/');
    const row = [...dlg().querySelectorAll<HTMLButtonElement>('.mv-list button')].find((b) => b.textContent === 'sub')!;
    expect(row).toBeDisabled();
  });

  it('copies, closes, toasts and leaves the browsed folder as it was', async () => {
    const { writes, container } = await openCopy('/d/a.txt');
    await up();
    await enter('top');
    await click('Copy here');
    expect(writes).toHaveLength(1);
    expect(writes[0]).toMatchObject({ url: '/__serv/api/fs/copy', headers: { 'X-Serv-Write': '1' } });
    expect(writes[0].body).toStrictEqual({ path: '/d/a.txt', dest: '/top/' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(toasts()).toEqual(['Copied “a.txt” to /top/']);
    expect(container.querySelector('[data-path="/d/a.txt"]')).not.toBeNull();
  });

  it('selects the copy when the destination is the browsed folder by then', async () => {
    const { state, container } = await openCopy('/d/a.txt');
    await up();
    await enter('top');
    const { gate, release } = deferred();
    state.gate = gate;
    await click('Copy here');
    go('/top/?browse');
    await settle();
    release();
    await settle();
    expect(container.querySelector('[data-path="/top/a.txt"]')).not.toBeNull();
    expect(selection()).toBe('/top/a.txt');
  });

  it('forgets the sizes of the destination and the folders above it', async () => {
    await openCopy('/d/a.txt');
    const forget = vi.spyOn(sizes, 'forget');
    await up();
    await enter('top');
    await click('Copy here');
    expect([...forget.mock.calls[0][0]]).toEqual(['/', '/top/']);
  });

  it('shows Copying… with Stop while it runs, and nothing else ends it', async () => {
    const { state } = await openCopy('/d/a.txt');
    await up();
    await enter('top');
    const { gate, release } = deferred();
    state.gate = gate;
    await click('Copy here');
    expect(hint()).toBe('Copying… A large folder takes a while.');
    expect(dlg().querySelector('.hint .spin')).not.toBeNull();
    expect([...dlg().querySelectorAll<HTMLButtonElement>('.mv-list button')].every((b) => b.disabled)).toBe(true);
    expect(screen.queryByRole('button', { name: 'Cancel' })).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Stop' }));
    press('Escape');
    fireEvent.mouseDown(document.querySelector('.scrim')!);
    flush();
    expect(dlg()).toBeInTheDocument();
    release();
    await settle();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('Stop aborts the request and says part may have been copied', async () => {
    const { state, writes } = await openCopy('/d/a.txt');
    await up();
    await enter('top');
    state.gate = new Promise(() => {});
    await click('Copy here');
    await click('Stop');
    expect(writes[0].signal.aborted).toBe(true);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(toasts()).toEqual(['Stopped copying “a.txt” to /top/.']);
  });

  it.each([
    [403, 'forbidden', 'upload is not allowed in /top/'],
    [409, 'conflict', 'the name is taken in the destination'],
  ])('a %i keeps the dialog open with the message and a toast', async (status, error, message) => {
    const { state } = await openCopy('/d/a.txt');
    await up();
    await enter('top');
    state.answer = { status, body: { error, message } };
    await click('Copy here');
    expect(hint()).toBe(message);
    expect(dlg().querySelector('.hint')!.classList.contains('err')).toBe(true);
    expect(toasts()).toEqual([message]);
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeInTheDocument();
    expect(copyHere()).not.toBeDisabled();
  });

  it('a partial copy closes the picker and shows the report', async () => {
    const { state } = await openCopy('/d/sub/');
    state.failed = [{ path: '/d/sub/l', isDir: false, status: 403, message: 'symlinks are not copied' }];
    await up();
    await enter('top');
    await click('Copy here');
    expect(screen.queryByRole('dialog')).toBeNull();
    const report = screen.getByRole('alertdialog', { name: 'Copied “sub”, but 1 item inside it wasn\'t' });
    expect(report.textContent).toContain('/d/sub/l');
    expect(report.textContent).toContain('symlinks are not copied');
    expect(report.textContent).not.toContain('stopped early');
    expect(toasts()).toEqual([]);
    await click('Close');
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });
});

describe('Duplicate', () => {
  it('copies into the entry’s own folder under a numbered name, and selects it', async () => {
    const { container, writes } = await mount();
    choose(container, '/d/a.txt', 'duplicate');
    await settle();
    expect(writes).toHaveLength(1);
    expect(writes[0].body).toStrictEqual({ path: '/d/a.txt', dest: '/d/', onConflict: 'rename' });
    expect(selection()).toBe('/d/a (1).txt');
    expect(toasts()).toEqual(['Duplicated as “a (1).txt”']);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.querySelector('.scrim')).toBeNull();
  });

  it('duplicates a folder with encoded paths', async () => {
    const { container, writes, dirs } = await mount();
    dirs['/d/'].push(entry(D, 'a b', 'directory'));
    go('/top/?browse');
    await settle();
    go('/d/?browse');
    await settle();
    choose(container, '/d/sub/', 'duplicate');
    await settle();
    expect(writes[0].body).toStrictEqual({ path: '/d/sub/', dest: '/d/', onConflict: 'rename' });
    expect(selection()).toBe('/d/sub (1)/');
  });

  it('shows the progress dialog only after a while, and starts nothing over it', async () => {
    const { container, state, writes } = await mount();
    const { gate, release } = deferred();
    state.gate = gate;
    vi.useFakeTimers();
    choose(container, '/d/a.txt', 'duplicate');
    expect(document.querySelector('.scrim [data-quiet]')).not.toBeNull();
    expect(screen.queryByRole('dialog')).toBeNull();

    // Tab and Enter still reach the rows behind the scrim.
    choose(container, '/d/b.txt', 'duplicate');
    choose(container, '/d/b.txt', 'rename');
    choose(container, '/d/b.txt', 'copy-to');
    choose(container, '/d/b.txt', 'move');
    choose(container, '/d/b.txt', 'delete');
    expect(writes).toHaveLength(1);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByRole('alertdialog')).toBeNull();

    vi.advanceTimersByTime(PROGRESS_DELAY_MS - 1);
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
    vi.advanceTimersByTime(1);
    flush();
    const progress = screen.getByRole('dialog', { name: 'Duplicating “a.txt”…' });
    expect(progress.querySelector('.bar.ind')).not.toBeNull();
    press('Escape');
    expect(progress).toBeInTheDocument();

    vi.useRealTimers();
    release();
    await settle();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(toasts()).toEqual(['Duplicated as “a (1).txt”']);
  });

  it('Stop aborts the request, refreshes and says part may have been copied', async () => {
    const { container, state, writes, dirs } = await mount();
    state.gate = new Promise(() => {});
    choose(container, '/d/sub/', 'duplicate');
    await new Promise((r) => setTimeout(r, PROGRESS_DELAY_MS + 20));
    flush();
    // What the server had made before the request was cut.
    dirs['/d/'].push(entry(D, 'sub (1)', 'directory'));
    await click('Stop');
    expect(writes[0].signal.aborted).toBe(true);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(toasts()).toEqual(['Stopped. Part of “sub” may have been copied to /d/.']);
    expect(container.querySelector('[data-path="/d/sub (1)/"]')).not.toBeNull();
  });

  it('a 207 reports every failure and that it stopped early', async () => {
    const { container, state } = await mount();
    state.failed = [
      { path: '/d/sub/latest', isDir: false, status: 403, message: 'symlinks are not copied' },
      { path: '/d/sub/closed', isDir: true, status: 403, message: "the folder can't be read" },
    ];
    state.stopped = true;
    choose(container, '/d/sub/', 'duplicate');
    await settle();
    const report = screen.getByRole('alertdialog', { name: 'Copied “sub”, but 2 items inside it weren\'t' });
    expect([...report.querySelectorAll('.dl-fails>div>span')].map((s) => s.textContent)).toEqual([
      '/d/sub/latestsymlinks are not copied',
      "/d/sub/closedthe folder can't be read",
    ]);
    expect(report.textContent).toContain('The copy stopped early, so more may be missing.');
    expect(selection()).toBe('/d/sub (1)/');
    expect(toasts()).toEqual([]);
    press('Escape');
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('a 403 shows an alert dialog with the server’s message', async () => {
    const { container, state } = await mount();
    state.answer = { status: 403, body: { error: 'forbidden', message: 'upload is not allowed in /d/' } };
    choose(container, '/d/a.txt', 'duplicate');
    await settle();
    const alert = screen.getByRole('alertdialog', { name: 'Couldn\'t duplicate “a.txt”' });
    expect(alert.textContent).toContain('upload is not allowed in /d/');
    expect(toasts()).toEqual([]);
    await click('Close');
    expect(screen.queryByRole('alertdialog')).toBeNull();
    // Nothing is left over: the next one runs.
    choose(container, '/d/a.txt', 'duplicate');
    await settle();
    expect(toasts()).toEqual(['Duplicated as “a (1).txt”']);
  });
});

describe('Upload here…', () => {
  const input = (c: HTMLElement) => c.querySelector('[data-upload-input]') as HTMLInputElement;
  const picked = (c: HTMLElement, name: string) => {
    Object.defineProperty(input(c), 'files', { value: [new File(['x'], name)], configurable: true });
    fireEvent.change(input(c));
    flush();
  };

  it('is offered on folders only, with upload', async () => {
    const a = await mount({ defaultCan: ['read', 'upload'] });
    expect(offeredFor(a.container, '/d/sub/')).toContain('upload-here');
    expect(offeredFor(a.container, '/d/a.txt')).not.toContain('upload-here');
    a.unmount();
    resetAll();
    const b = await mount({ defaultCan: ['read', 'mkdir', 'rename'] });
    expect(offeredFor(b.container, '/d/sub/')).not.toContain('upload-here');
  });

  it('opens the picker in the click and sends the files to that folder', async () => {
    const { container, uploads } = await mount();
    const clicked = vi.spyOn(HTMLInputElement.prototype, 'click');
    choose(container, '/d/sub/', 'upload-here');
    expect(clicked).toHaveBeenCalledTimes(1);
    expect(clicked.mock.instances[0]).toBe(input(container));
    picked(container, 'n.txt');
    expect(uploads[0].req).toMatchObject({ dir: '/d/sub/', name: 'n.txt', onConflict: 'fail' });

    // The target was for that one pick.
    picked(container, 'm.txt');
    expect(uploads[1].req.dir).toBe('/d/');

    const forget = vi.spyOn(sizes, 'forget');
    uploads[0].reply(200, entry('/d/sub/', 'n.txt'));
    await settle();
    expect([...forget.mock.calls[0][0]]).toEqual(['/', '/d/', '/d/sub/']);
  });

  it('a cancelled pick does not redirect the next upload', async () => {
    const { container, uploads } = await mount();
    choose(container, '/d/sub/', 'upload-here');
    fireEvent(input(container), new Event('cancel', { bubbles: true }));
    picked(container, 'n.txt');
    expect(uploads[0].req.dir).toBe('/d/');

    // Without the event, the header's Upload starts over too.
    choose(container, '/d/sub/', 'upload-here');
    fireEvent.click(screen.getByTitle('Upload files'));
    picked(container, 'm.txt');
    expect(uploads[1].req.dir).toBe('/d/');
  });

  it('leaving the folder forgets the target', async () => {
    const { container, uploads } = await mount();
    choose(container, '/d/sub/', 'upload-here');
    go('/top/?browse');
    await settle();
    picked(container, 'n.txt');
    expect(uploads[0].req.dir).toBe('/top/');
  });

  it('a 403 shows on the queue row and in one toast that names the folder', async () => {
    const { container, uploads } = await mount();
    choose(container, '/d/sub/', 'upload-here');
    picked(container, 'n.txt');
    uploads[0].reply(403, { error: 'forbidden', message: 'upload is not allowed in /d/sub/' });
    await settle();
    expect(screen.getByRole('region', { name: 'Uploads' }).textContent).toContain('upload is not allowed in /d/sub/');
    expect(toasts()).toEqual(['Couldn\'t upload “n.txt”: upload is not allowed in /d/sub/']);
  });
});

describe('the folder menu’s write actions', () => {
  it.each([
    [['read'] as Op[], []],
    [['read', 'mkdir'] as Op[], ['new-folder']],
    [['read', 'edit'] as Op[], ['new-file']],
    [['read', 'upload'] as Op[], ['new-paste', 'upload']],
    [ALL, NEW],
  ])('goes by %j', async (can, ids) => {
    const { container } = await mount({ defaultCan: can });
    openFolderMenu(container);
    expect(offered(NEW)).toEqual(ids);
  });

  it('comes first in the menu, with the labels and hints', async () => {
    const { container } = await mount();
    openFolderMenu(container);
    const items = [...document.querySelectorAll('.menu [role=menuitem]')].slice(0, 4).map((b) => b.textContent);
    expect(items).toEqual(['New folderShift+N', 'New fileShift+F', 'New pasteShift+P', 'Upload']);
  });

  it.each([
    ['new-folder', 'New folder'],
    ['new-file', 'New file'],
    ['new-paste', 'New paste'],
  ])('%s opens its dialog', async (id, name) => {
    const { container } = await mount();
    openFolderMenu(container);
    pick(id);
    expect(screen.getByRole('dialog', { name })).toBeInTheDocument();
  });

  it('Upload opens the picker for the browsed folder', async () => {
    const { container, uploads } = await mount();
    const clicked = vi.spyOn(HTMLInputElement.prototype, 'click');
    openFolderMenu(container);
    pick('upload');
    expect(clicked).toHaveBeenCalledTimes(1);
    const input = container.querySelector('[data-upload-input]') as HTMLInputElement;
    Object.defineProperty(input, 'files', { value: [new File(['x'], 'n.txt')], configurable: true });
    fireEvent.change(input);
    flush();
    expect(uploads[0].req.dir).toBe('/d/');
  });

  it.each([
    ['N', 'New folder'],
    ['F', 'New file'],
    ['P', 'New paste'],
  ])('Shift+%s opens %s whatever is selected, and nothing over a dialog', async (key, name) => {
    await mount();
    select(D, '/d/a.txt');
    flush();
    press(key, { shiftKey: true });
    expect(screen.getByRole('dialog', { name })).toBeInTheDocument();
    for (const k of ['N', 'F', 'P']) press(k, { shiftKey: true });
    expect(screen.getAllByRole('dialog')).toHaveLength(1);
    expect(screen.getByRole('dialog', { name })).toBeInTheDocument();
  });
});

describe('copying a root of several served folders', () => {
  it('starts at the top level, which takes nothing, and copies into another root', async () => {
    const served = {
      '/': [entry('/', 'Photos', 'directory'), entry('/', 'Videos', 'directory')],
      '/Photos/': [] as Entry[],
      '/Videos/': [] as Entry[],
    };
    const { container, writes } = await mount({ info: MULTI_INFO, dirs: served, can: { '/': ['read'] } }, '/');
    choose(container, '/Videos/', 'copy-to');
    await settle();
    expect(dlg().querySelector('.path')!.textContent).toBe('/');
    expect(hint()).toBe('Choose a folder to copy into.');
    expect(copyHere()).toBeDisabled();
    await enter('Photos');
    expect(copyHere()).not.toBeDisabled();
    await click('Copy here');
    expect(writes).toHaveLength(1);
    expect(writes[0].body).toMatchObject({ path: '/Videos/', dest: '/Photos/' });
  });
});
