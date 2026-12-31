import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { Browser, browserHandle } from '.';
import { Grid } from './Grid';
import { List } from './List';
import { menuRequest } from './menu';
import { listings } from '../api/cache';
import type { Entry, SizeResponse } from '../api/types';
import { mode, path } from '../app/router';
import { browserOrder, resetOrder, setDefaultSortForTest, setFilter, setView, type FilterId } from './order';
import { selection } from './selection';
import { entry, fakeLayout, go, INFO, listing, MULTI_INFO, press, resetAll, settle, stubServer } from './testutil';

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

const rowPaths = (c: HTMLElement) => [...c.querySelectorAll('[role=option]')].map((r) => r.getAttribute('data-path'));
const selected = (c: HTMLElement) => c.querySelector('[aria-selected=true]')?.getAttribute('data-path') ?? null;
const listCalls = (fn: ReturnType<typeof stubServer>) =>
  fn.mock.calls.map((c) => String(c[0])).filter((u) => u.startsWith('/__serv/api/list'));
const sizeCalls = (fn: ReturnType<typeof stubServer>) =>
  fn.mock.calls.map((c) => String(c[0])).filter((u) => u.startsWith('/__serv/api/size'));

const D = '/d/';
const basic = () =>
  listing(D, [
    entry(D, 'file10.txt', 'text', { size: 10, mtime: 1 }),
    entry(D, 'file2.txt', 'text', { size: 30, mtime: 3 }),
    entry(D, 'pic.png', 'image', { size: 20, mtime: 2, mime: 'image/png' }),
    entry(D, 'sub', 'directory'),
  ]);

async function mount(url: string, lists: Parameters<typeof stubServer>[0]) {
  const fn = stubServer(lists);
  go(url);
  const r = render(() => <Browser />);
  await settle();
  return { ...r, fn };
}

function many(n: number, dirs = 0): Entry[] {
  const out: Entry[] = [];
  for (let i = 0; i < dirs; i++) out.push(entry(D, `dir${i}`, 'directory'));
  for (let i = 0; i < n - dirs; i++) out.push(entry(D, `f${i}.png`, 'image', { size: i, mime: 'image/png' }));
  return out;
}

describe('states', () => {
  it('shows loading until the listing arrives', async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const real = stubServer({ lists: { [D]: basic() } });
    vi.stubGlobal(
      'fetch',
      vi.fn(async (u: RequestInfo | URL, init?: RequestInit) => {
        if (String(u).startsWith('/__serv/api/list')) await gate;
        return real(u, init);
      }),
    );
    go(D);
    const { container } = render(() => <Browser />);
    await settle();
    expect(container.querySelector('[data-state=loading]')).not.toBeNull();
    release();
    await settle();
    expect(container.querySelector('[data-state=loading]')).toBeNull();
    expect(rowPaths(container)).toHaveLength(4);
  });

  it('shows the empty state, with a way to show hidden files', async () => {
    const { container } = await mount(D, { lists: { [D]: listing(D, []) } });
    expect(container.querySelector('[data-state=empty]')).not.toBeNull();
    expect(screen.getByText('This folder is empty')).toBeInTheDocument();
    const state = container.querySelector('[data-state=empty]') as HTMLElement;
    expect(state.querySelector('button')).toHaveTextContent('Show hidden files');
  });

  it('shows 404 with a link to the parent', async () => {
    const { container } = await mount('/a/gone/', { lists: { '/a/gone/': 404 } });
    expect(container.querySelector('[data-state=not-found]')).not.toBeNull();
    expect(screen.getByText('404')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Go to /a/' })).toHaveAttribute('href', '/a/');
  });

  it('shows 403', async () => {
    const { container } = await mount('/a/private/', { lists: { '/a/private/': 403 } });
    expect(container.querySelector('[data-state=forbidden]')).not.toBeNull();
    expect(screen.getByText(/Can't open this folder/)).toBeInTheDocument();
    expect(screen.getByRole('link', { name: /Back to \/a\// })).toBeInTheDocument();
  });

  it('shows the host wording for 403 unless sign-in is on', async () => {
    await mount('/a/private/', { lists: { '/a/private/': 403 } });
    expect(screen.getByText(/serv isn't allowed to read/)).toBeInTheDocument();
    expect(screen.queryByText(/You don't have access/)).toBeNull();
  });

  it('says you have no access on 403 with sign-in on, and who is signed in', async () => {
    const { container } = await mount('/a/private/', {
      lists: { '/a/private/': 403 },
      info: { ...INFO, auth: true, user: 'bob', signIn: '/__serv?login' },
    });
    const state = container.querySelector('[data-state=forbidden]') as HTMLElement;
    expect(state.textContent).toContain("You don't have access to /a/private/");
    expect(state.textContent).toContain('Signed in as bob');
    expect(state.textContent).not.toContain("serv isn't allowed");
    expect(screen.getByRole('link', { name: /Back to \/a\// })).toHaveAttribute('href', '/a/');
  });

  it('leaves out the name on 403 for an anonymous caller', async () => {
    const { container } = await mount('/a/private/', {
      lists: { '/a/private/': 403 },
      info: { ...INFO, auth: true, signIn: null },
    });
    const state = container.querySelector('[data-state=forbidden]') as HTMLElement;
    expect(state.textContent).toContain("You don't have access to /a/private/");
    expect(state.textContent).not.toContain('Signed in as');
  });

  it('asks for a sign-in on 401, coming back to this folder', async () => {
    const { container } = await mount('/a/my dir/', {
      lists: { '/a/my dir/': 401 },
      info: { ...INFO, auth: true, signIn: '/__serv?login' },
    });
    expect(container.querySelector('[data-state=sign-in]')).not.toBeNull();
    expect(screen.getByText('Sign in to open this folder')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Sign in' })).toHaveAttribute(
      'href',
      '/__serv?login&next=' + encodeURIComponent('/a/my%20dir/'),
    );
    expect(screen.getByRole('link', { name: /Back to \/a\// })).toHaveAttribute('href', '/a/');
  });

  it('waits for info before it shows the sign-in state', async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const real = stubServer({ lists: { '/p/': 401 }, info: { ...INFO, auth: true, signIn: '/__serv?login' } });
    vi.stubGlobal(
      'fetch',
      vi.fn(async (u: RequestInfo | URL, init?: RequestInit) => {
        if (String(u).startsWith('/__serv/api/info')) await gate;
        return real(u, init);
      }),
    );
    go('/p/');
    const { container } = render(() => <Browser />);
    await settle();
    expect(container.querySelector('[data-state=sign-in]')).toBeNull();
    expect(container.querySelector('[data-state=loading]')).not.toBeNull();
    release();
    await settle();
    expect(container.querySelector('[data-state=sign-in]')).not.toBeNull();
  });

  it('falls back to the plain failure on 401 when no sign-in URL exists', async () => {
    const { container } = await mount('/p/', { lists: { '/p/': 401 }, info: { ...INFO, signIn: null } });
    expect(container.querySelector('[data-state=sign-in]')).toBeNull();
    expect(container.querySelector('[data-state=error]')).not.toBeNull();
    expect(screen.getByText('401')).toBeInTheDocument();
  });

  it('shows other errors with a retry', async () => {
    const lists: Record<string, number | ReturnType<typeof listing>> = { [D]: 500 };
    const { container, fn } = await mount(D, { lists });
    expect(container.querySelector('[data-state=error]')).not.toBeNull();
    expect(screen.getByText('500')).toBeInTheDocument();
    lists[D] = basic();
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    await settle();
    expect(listCalls(fn)).toHaveLength(2);
    expect(rowPaths(container)).toHaveLength(4);
  });

  it('aborts the old request when the path changes', async () => {
    const signals: AbortSignal[] = [];
    const real = stubServer({ lists: { '/b/': listing('/b/', [entry('/b/', 'x.txt')]) } });
    vi.stubGlobal(
      'fetch',
      vi.fn((u: RequestInfo | URL, init?: RequestInit) => {
        if (String(u).includes('path=%2Fa%2F') || String(u).includes('path=/a/')) {
          signals.push(init!.signal!);
          return new Promise<Response>((_, reject) =>
            init!.signal!.addEventListener('abort', () => reject(new DOMException('a', 'AbortError'))),
          );
        }
        return real(u, init);
      }),
    );
    go('/a/');
    const { container } = render(() => <Browser />);
    await settle();
    expect(signals).toHaveLength(1);
    go('/b/');
    await settle();
    expect(signals[0].aborted).toBe(true);
    expect(rowPaths(container)).toEqual(['/b/x.txt']);
  });
});

describe('list view', () => {
  it('shows icon, name, size, modified and kind columns', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const row = container.querySelector('[data-path="/d/pic.png"]')!;
    expect(row.querySelector('.c-ico svg')).not.toBeNull();
    expect(row.querySelector('.nm')).toHaveTextContent('pic.png');
    expect(row.querySelector('.nm')).toHaveAttribute('href', '/d/pic.png?view');
    expect(row.querySelector('.c-size')).toHaveTextContent('20 B');
    expect(row.querySelector('.c-mod')!.textContent).not.toBe('');
    expect(row.querySelector('.c-kind')).toHaveTextContent('PNG image');
  });

  it('sizes the listbox to hold every row, so whatever follows it starts below the last row', async () => {
    // The sticky header is its own 36px above the listbox; the rows start at the listbox's top.
    const { container } = await mount(D, { lists: { [D]: listing(D, many(9)) } });
    const box = container.querySelector('.vlist') as HTMLElement;
    expect(box.style.height).toBe(`${9 * 42}px`);
  });

  it('sorts from the column headers and persists serv:sort', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    expect(rowPaths(container)).toEqual(['/d/sub/', '/d/file2.txt', '/d/file10.txt', '/d/pic.png']);
    fireEvent.click(screen.getByRole('button', { name: 'Sort by Size' }));
    flush();
    expect(rowPaths(container)).toEqual(['/d/sub/', '/d/file2.txt', '/d/pic.png', '/d/file10.txt']);
    expect(JSON.parse(localStorage.getItem('serv:sort')!)).toMatchObject({ key: 'size', dir: 'desc' });
    fireEvent.click(screen.getByRole('button', { name: 'Sort by Size' }));
    flush();
    expect(rowPaths(container)).toEqual(['/d/sub/', '/d/file10.txt', '/d/pic.png', '/d/file2.txt']);
    fireEvent.click(screen.getByRole('button', { name: 'Sort by Modified' }));
    flush();
    expect(rowPaths(container)).toEqual(['/d/sub/', '/d/file2.txt', '/d/pic.png', '/d/file10.txt']);
    fireEvent.click(screen.getByRole('button', { name: 'Sort by Name' }));
    flush();
    fireEvent.click(screen.getByRole('button', { name: 'Sort by Name' }));
    flush();
    expect(rowPaths(container)).toEqual(['/d/sub/', '/d/pic.png', '/d/file10.txt', '/d/file2.txt']);
  });

  it("starts from the server's default sort until a column header is clicked", async () => {
    setDefaultSortForTest('date desc');
    resetOrder();
    flush();
    const { container } = await mount(D, { lists: { [D]: basic() } });
    expect(rowPaths(container)).toEqual(['/d/sub/', '/d/file2.txt', '/d/pic.png', '/d/file10.txt']);
    expect(screen.getByRole('button', { name: /^Sort: Modified/ })).toBeTruthy();
    expect(localStorage.getItem('serv:sort')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Sort by Size' }));
    flush();
    expect(rowPaths(container)).toEqual(['/d/sub/', '/d/file2.txt', '/d/pic.png', '/d/file10.txt']);
    fireEvent.click(screen.getByRole('button', { name: 'Sort by Name' }));
    flush();
    expect(rowPaths(container)).toEqual(['/d/sub/', '/d/file2.txt', '/d/file10.txt', '/d/pic.png']);
    expect(JSON.parse(localStorage.getItem('serv:sort')!)).toMatchObject({ key: 'name', dir: 'asc' });
  });

  it('sorts from the sort menu', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    fireEvent.click(screen.getByRole('button', { name: /^Sort:/ }));
    flush();
    fireEvent.click(screen.getByRole('menuitemradio', { name: /Kind/ }));
    flush();
    expect(browserOrder().sort.key).toBe('kind');
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: /Folders first/ }));
    flush();
    // Kind labels: Folder, Plain text, PNG image.
    expect(rowPaths(container)).toEqual(['/d/sub/', '/d/file2.txt', '/d/file10.txt', '/d/pic.png']);
    expect(browserOrder().sort.foldersFirst).toBe(false);
    fireEvent.click(screen.getByRole('menuitemradio', { name: 'Z to A' }));
    flush();
    expect(rowPaths(container)).toEqual(['/d/pic.png', '/d/file2.txt', '/d/file10.txt', '/d/sub/']);
  });

  it('filters with chips derived from the kinds present', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const chips = [...container.querySelectorAll('.chip')].map((c) => c.textContent);
    expect(chips).toEqual(['All4', 'Folders1', 'Images1', 'Documents2']);
    fireEvent.click(screen.getByRole('button', { name: /^Images/ }));
    flush();
    expect(rowPaths(container)).toEqual(['/d/pic.png']);
    expect(browserOrder().filter).toBe('images');
    expect(container.querySelector('.summary')).toHaveTextContent('1 item');
    fireEvent.click(screen.getByRole('button', { name: /^All/ }));
    flush();
    expect(rowPaths(container)).toHaveLength(4);
  });

  it('the hidden toggle refetches with hidden=1 and is persisted', async () => {
    const withHidden = listing(D, [...basic().entries, entry(D, '.env', 'text')]);
    const { container, fn } = await mount(D, { lists: { [D]: basic() }, hiddenLists: { [D]: withHidden } });
    expect(rowPaths(container)).not.toContain('/d/.env');
    fireEvent.click(screen.getByRole('button', { name: 'Show hidden files' }));
    await settle();
    expect(listCalls(fn).at(-1)).toContain('hidden=1');
    expect(localStorage.getItem('serv:hidden')).toBe('1');
    expect(rowPaths(container)).toContain('/d/.env');
    expect(container.querySelector('[data-path="/d/.env"]')).toHaveClass('dim');
    fireEvent.click(screen.getByRole('button', { name: 'Hide hidden files' }));
    await settle();
    expect(rowPaths(container)).not.toContain('/d/.env');
    expect(localStorage.getItem('serv:hidden')).toBe('0');
  });

  it('switches views and persists serv:view', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    expect(container.querySelector('[data-view=list]')).not.toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Grid view' }));
    flush();
    expect(container.querySelector('[data-view=grid]')).not.toBeNull();
    expect(localStorage.getItem('serv:view')).toBe('grid');
  });
});

describe('keyboard', () => {
  it('j/k and arrows move, g/G jump, Enter opens a folder, h goes up', async () => {
    const { container } = await mount(D, { lists: { [D]: basic(), '/d/sub/': listing('/d/sub/', []), '/': listing('/', [entry('/', 'd', 'directory')]) } });
    expect(selected(container)).toBeNull();
    press('j');
    expect(selected(container)).toBe('/d/sub/');
    press('j');
    press('ArrowDown');
    expect(selected(container)).toBe('/d/file10.txt');
    press('k');
    expect(selected(container)).toBe('/d/file2.txt');
    press('ArrowUp');
    press('ArrowUp');
    expect(selected(container)).toBe('/d/sub/');
    press('G', { shiftKey: true });
    expect(selected(container)).toBe('/d/pic.png');
    press('j');
    expect(selected(container)).toBe('/d/pic.png');
    press('g');
    expect(selected(container)).toBe('/d/sub/');
    press('Enter');
    await settle();
    expect(path()).toBe('/d/sub/');
    press('h');
    await settle();
    expect(path()).toBe('/d/');
    press('Backspace');
    await settle();
    expect(path()).toBe('/');
    expect(selected(container)).toBe('/d/');
  });

  it('h and Backspace do nothing when the listing has parent: null', async () => {
    const closed = { ...listing('/d/sub/', [entry('/d/sub/', 'x.txt')]), parent: null };
    await mount('/d/sub/', { lists: { '/d/sub/': closed } });
    press('h');
    await settle();
    expect(path()).toBe('/d/sub/');
    press('Backspace');
    await settle();
    expect(path()).toBe('/d/sub/');
  });

  it("h goes to the listing's parent when it has one", async () => {
    await mount('/d/sub/', { lists: { '/d/sub/': listing('/d/sub/', [entry('/d/sub/', 'x.txt')]) } });
    press('h');
    await settle();
    expect(path()).toBe('/d/');
  });

  it('h goes up before a listing has loaded', async () => {
    vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>(() => {})));
    go('/d/sub/');
    render(() => <Browser />);
    await settle();
    press('h');
    await settle();
    expect(path()).toBe('/d/');
  });

  it('Enter or o on a file opens its ?view URL', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('G', { shiftKey: true });
    press('o');
    expect(location.pathname + location.search).toBe('/d/pic.png?view');
    expect(mode()).toBe('view');
    go(D);
    press('k');
    press('Enter');
    expect(location.pathname + location.search).toBe('/d/file10.txt?view');
    expect(container).toBeTruthy();
  });

  const nameLink = (c: HTMLElement, p: string) => c.querySelector<HTMLAnchorElement>(`[role=option][data-path="${p}"] a`)!;
  const pressOn = (el: Element, key: string) => {
    el.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
    flush();
  };

  it('Enter opens the entry after clicking its name link in the list', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const a = nameLink(container, '/d/file10.txt');
    fireEvent.click(a);
    a.focus();
    flush();
    expect(selected(container)).toBe('/d/file10.txt');
    pressOn(a, 'Enter');
    expect(location.pathname + location.search).toBe('/d/file10.txt?view');
  });

  it('Enter opens the moved selection, not the clicked name link', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const a = nameLink(container, '/d/sub/');
    fireEvent.click(a);
    a.focus();
    flush();
    pressOn(a, 'j');
    pressOn(a, 'j');
    expect(selected(container)).toBe('/d/file10.txt');
    pressOn(a, 'Enter');
    expect(location.pathname + location.search).toBe('/d/file10.txt?view');
  });

  it('Enter opens the entry after clicking its name link in the grid', async () => {
    setView('grid');
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const a = nameLink(container, '/d/pic.png');
    fireEvent.click(a);
    a.focus();
    flush();
    pressOn(a, 'Enter');
    expect(location.pathname + location.search).toBe('/d/pic.png?view');
  });

  it('left and right move in the grid', async () => {
    setView('grid');
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('ArrowRight');
    expect(selected(container)).toBe('/d/sub/');
    press('ArrowRight');
    expect(selected(container)).toBe('/d/file2.txt');
    press('ArrowLeft');
    expect(selected(container)).toBe('/d/sub/');
  });

  it('up and down move a whole row in the grid', async () => {
    setView('grid');
    const { container } = await mount(D, { lists: { [D]: listing(D, many(30)) } });
    const cols = container.querySelector('.grow')!.querySelectorAll('[role=option]').length;
    expect(cols).toBeGreaterThan(1);
    press('j');
    press('j');
    expect(selected(container)).toBe(rowPaths(container)[cols]);
    press('k');
    expect(selected(container)).toBe(rowPaths(container)[0]);
  });

  it('restores the selection when returning from a viewer', async () => {
    const { container } = await mount('/d/file10.txt?view', { lists: { [D]: basic() } });
    expect(selection()).toBe('/d/file10.txt');
    // The viewer moved to a sibling, then closed.
    go('/d/pic.png?view');
    go(D);
    await settle();
    expect(selected(container)).toBe('/d/pic.png');
  });

  it('restores the selection when returning to the parent folder', async () => {
    const { container } = await mount('/d/sub/', {
      lists: { [D]: basic(), '/d/sub/': listing('/d/sub/', [entry('/d/sub/', 'x.txt')]) },
    });
    press('j');
    go(D);
    await settle();
    expect(selected(container)).toBe('/d/sub/');
    // Coming back into the subfolder restores its own selection too.
    go('/d/sub/');
    await settle();
    expect(selected(container)).toBe('/d/sub/x.txt');
  });

  it('scrolls the selection into view', async () => {
    // jsdom has no scroll height; the virtualizer clamps scrolls to it.
    vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(5000 * 42 + 36);
    const { container } = await mount(D, { lists: { [D]: listing(D, many(5000)) } });
    const scroller = container.querySelector('.scroll') as HTMLElement;
    const spy = vi.fn((o: ScrollToOptions) => {
      scroller.scrollTop = o.top ?? 0;
      scroller.dispatchEvent(new Event('scroll'));
    });
    scroller.scrollTo = spy as unknown as typeof scroller.scrollTo;
    press('G', { shiftKey: true });
    await settle();
    expect(spy).toHaveBeenCalled();
    expect(rowPaths(container)).toContain('/d/f4999.png');
    expect(rowPaths(container)).not.toContain('/d/f0.png');
  });
});

const allSelected = (c: HTMLElement) =>
  [...c.querySelectorAll('[aria-selected=true]')].map((r) => r.getAttribute('data-path'));
const cursorRow = (c: HTMLElement) => c.querySelector('[role=option].cur')?.getAttribute('data-path') ?? null;
const said = (c: HTMLElement) => c.querySelector('.browser > [role=status]')!.textContent;
const [SUB, F2, F10, PIC] = ['/d/sub/', '/d/file2.txt', '/d/file10.txt', '/d/pic.png'];
const EVERY = [SUB, F2, F10, PIC];
const shift = (key: string) => press(key, { shiftKey: true });
const selectEverything = () => press('a', { ctrlKey: true });
const refilter = (id: FilterId) => {
  setFilter(id);
  flush();
};
const chip = (name: RegExp) => {
  fireEvent.click(screen.getByRole('button', { name }));
  flush();
};

describe('multi-selection from the keyboard', () => {
  it('Shift+arrows extend and shrink from the anchor in the list', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    press('j');
    expect(allSelected(container)).toEqual([F2]);
    shift('ArrowDown');
    expect(allSelected(container)).toEqual([F2, F10]);
    shift('ArrowDown');
    shift('ArrowDown');
    expect(allSelected(container)).toEqual([F2, F10, PIC]);
    expect(cursorRow(container)).toBe(PIC);
    shift('ArrowUp');
    expect(allSelected(container)).toEqual([F2, F10]);
    shift('ArrowUp');
    shift('ArrowUp');
    expect(allSelected(container)).toEqual([SUB, F2]);
    expect(cursorRow(container)).toBe(SUB);
    // Left and right mean nothing in the list.
    shift('ArrowRight');
    shift('ArrowLeft');
    expect(allSelected(container)).toEqual([SUB, F2]);
  });

  it('Shift+arrows after Esc range from the cursor', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    press('j');
    shift('ArrowDown');
    shift('ArrowDown');
    press('Escape');
    expect(allSelected(container)).toEqual([]);
    expect(cursorRow(container)).toBe(PIC);
    shift('ArrowUp');
    expect(allSelected(container)).toEqual([F10, PIC]);
  });

  it('Shift+arrows with no cursor start at the first entry', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    shift('ArrowDown');
    expect(allSelected(container)).toEqual([SUB]);
    shift('ArrowDown');
    expect(allSelected(container)).toEqual([SUB, F2]);
  });

  it('Shift+left and right move one tile, and Shift+down a whole row, in the grid', async () => {
    setView('grid');
    const { container } = await mount(D, { lists: { [D]: listing(D, many(30)) } });
    const cols = container.querySelector('.grow')!.querySelectorAll('[role=option]').length;
    const order = rowPaths(container);
    press('j');
    shift('ArrowRight');
    shift('ArrowRight');
    expect(allSelected(container)).toEqual(order.slice(0, 3));
    shift('ArrowLeft');
    expect(allSelected(container)).toEqual(order.slice(0, 2));
    shift('ArrowDown');
    expect(allSelected(container)).toEqual(order.slice(0, cols + 2));
    shift('ArrowUp');
    expect(allSelected(container)).toEqual(order.slice(0, 2));
  });

  it('Space removes and adds the cursor entry, leaving the cursor in place', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press(' ');
    expect(allSelected(container)).toEqual([]);
    press('j');
    press('j');
    shift('ArrowDown');
    expect(allSelected(container)).toEqual([F2, F10]);
    press(' ');
    expect(allSelected(container)).toEqual([F2]);
    expect(cursorRow(container)).toBe(F10);
    press(' ');
    expect(allSelected(container)).toEqual([F2, F10]);
    expect(cursorRow(container)).toBe(F10);
  });

  it('Space removes a single selected entry, and pressed again picks it', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    press(' ');
    expect(allSelected(container)).toEqual([]);
    expect(cursorRow(container)).toBe(SUB);
    press(' ');
    expect(allSelected(container)).toEqual([SUB]);
    expect(container.querySelector('.scroll')).toHaveAttribute('data-selecting');
    press(' ');
    expect(allSelected(container)).toEqual([]);
  });

  it('leaves Space to a button in a row', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    selectEverything();
    const ev = new KeyboardEvent('keydown', { key: ' ', bubbles: true, cancelable: true });
    container.querySelector('.row .more')!.dispatchEvent(ev);
    flush();
    expect(ev.defaultPrevented).toBe(false);
    expect(allSelected(container)).toEqual(EVERY);
  });

  it('mod+A selects exactly what a kind filter shows, and leaves the cursor', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    chip(/^Documents/);
    press('j');
    press('a', { metaKey: true });
    expect(allSelected(container)).toEqual([F2, F10]);
    expect(cursorRow(container)).toBe(F2);
    // The selection bar has the chips' place, so the filter changes from elsewhere.
    refilter('all');
    expect(allSelected(container)).toEqual([F2, F10]);
  });

  it('Esc clears the selection, leaving nothing selected and the cursor in place', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    press('j');
    selectEverything();
    expect(allSelected(container)).toEqual(EVERY);
    press('Escape');
    expect(allSelected(container)).toEqual([]);
    expect(browserHandle()!.selection()).toEqual([]);
    expect(cursorRow(container)).toBe(F2);
    press('Escape');
    expect(allSelected(container)).toEqual([]);
    // The keyboard carries on from where it was.
    press('j');
    expect(allSelected(container)).toEqual([F10]);
  });

  it('Esc leaves a single plain selection alone', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    press('j');
    press('Escape');
    expect(allSelected(container)).toEqual([F2]);
  });

  it('Enter, and coming back from the viewer, work after a clear', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    press('j');
    selectEverything();
    press('Escape');
    press('Enter');
    expect(location.pathname + location.search).toBe(`${F2}?view`);
    flush();
    go(D);
    await settle();
    expect(allSelected(container)).toEqual([F2]);
  });

  it('Esc closes the sort menu and keeps the selection', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    selectEverything();
    const sort = screen.getByRole('button', { name: /^Sort:/ });
    fireEvent.click(sort);
    flush();
    fireEvent.keyDown(screen.getByRole('menuitemcheckbox', { name: /Folders first/ }), { key: 'Escape' });
    flush();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(document.activeElement).toBe(sort);
    expect(allSelected(container)).toEqual(EVERY);
    // With the menu closed, Esc is the browser's again.
    fireEvent.keyDown(sort, { key: 'Escape' });
    flush();
    expect(allSelected(container)).toEqual([]);
  });

  it('a plain j collapses the selection to one entry', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    selectEverything();
    press('j');
    expect(allSelected(container)).toEqual([F2]);
  });

  it('Enter and o open the cursor entry while several are selected', async () => {
    await mount(D, { lists: { [D]: basic() } });
    press('j');
    press('j');
    shift('ArrowDown');
    press('Enter');
    expect(location.pathname + location.search).toBe(`${F10}?view`);
    go(D);
    await settle();
    press('a', { ctrlKey: true });
    press('o');
    expect(location.pathname + location.search).toBe(`${F10}?view`);
  });
});

describe('multi-selection lifetime', () => {
  it('clears when the folder changes', async () => {
    const { container } = await mount(D, {
      lists: { [D]: basic(), '/d/sub/': listing('/d/sub/', [entry('/d/sub/', 'x'), entry('/d/sub/', 'y')]) },
    });
    press('j');
    selectEverything();
    go('/d/sub/');
    await settle();
    expect(allSelected(container)).toEqual([]);
    go(D);
    await settle();
    expect(allSelected(container)).toEqual([SUB]);
    expect(browserHandle()!.selection().map((e) => e.path)).toEqual([SUB]);
  });

  it('is pruned by a filter change', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    selectEverything();
    refilter('documents');
    expect(allSelected(container)).toEqual([F2, F10]);
    refilter('all');
    expect(allSelected(container)).toEqual([F2, F10]);
  });

  it('is pruned by a refresh that drops an entry', async () => {
    const lists = { [D]: basic() };
    const { container } = await mount(D, { lists });
    selectEverything();
    lists[D] = listing(D, basic().entries.filter((e) => e.path !== F2));
    await browserHandle()!.refresh();
    await settle();
    expect(allSelected(container)).toEqual([SUB, F10, PIC]);
    lists[D] = basic();
    await browserHandle()!.refresh();
    await settle();
    expect(allSelected(container)).toEqual([SUB, F10, PIC]);
  });

  it('is pruned, not cleared, by the hidden toggle, even with a #name in the URL', async () => {
    const withHidden = listing(D, [...basic().entries, entry(D, '.env', 'text')]);
    const { container } = await mount(`${D}#pic.png`, {
      lists: { [D]: basic() },
      hiddenLists: { [D]: withHidden },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Show hidden files' }));
    await settle();
    selectEverything();
    expect(allSelected(container)).toHaveLength(5);
    fireEvent.click(screen.getByRole('button', { name: 'Hide hidden files' }));
    await settle();
    expect(allSelected(container)).toEqual(EVERY);
    listings.clear();
    fireEvent.click(screen.getByRole('button', { name: 'Show hidden files' }));
    await settle();
    expect(allSelected(container)).toEqual(EVERY);
  });

  it('returning from a viewer restores one selection', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    selectEverything();
    go(`${PIC}?view`);
    go(D);
    await settle();
    expect(allSelected(container)).toEqual([PIC]);
    expect(said(container)).toBe('Selection cleared');
  });
});

describe('multi-selection for views and assistive technology', () => {
  for (const v of ['list', 'grid'] as const) {
    it(`marks every selected entry in the ${v} view, and the cursor among them`, async () => {
      setView(v);
      const { container } = await mount(D, { lists: { [D]: basic() } });
      const box = container.querySelector('[role=listbox]')!;
      expect(box).toHaveAttribute('aria-multiselectable', 'true');
      press('j');
      expect(box).not.toHaveAttribute('data-multi');
      selectEverything();
      expect(box).toHaveAttribute('data-multi');
      expect(allSelected(container)).toEqual(EVERY);
      expect(container.querySelectorAll('[role=option].sel')).toHaveLength(4);
      expect(container.querySelectorAll('[role=option].cur')).toHaveLength(1);
      expect(cursorRow(container)).toBe(SUB);
    });
  }

  it('announces the count, then that the selection is cleared', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    expect(said(container)).toBe('');
    press('j');
    expect(said(container)).toBe('');
    shift('ArrowDown');
    shift('ArrowDown');
    expect(said(container)).toBe('3 selected');
    press('Escape');
    expect(said(container)).toBe('Selection cleared');
  });

  it('shows the name in the footer for one entry and the count for more', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const foot = () => container.querySelector('.foot .sp')!;
    press('j');
    press('j');
    expect(foot()).toHaveTextContent('file2.txt · 30 B');
    shift('ArrowDown');
    expect(foot()).toHaveTextContent('2 selected');
  });

  it('gives the handle the selection, and one selected entry only when exactly one is', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const h = browserHandle()!;
    const paths = () => h.selection().map((e) => e.path);
    expect(paths()).toEqual([]);
    h.setSelection([PIC, F2]);
    flush();
    expect(paths()).toEqual([F2, PIC]);
    expect(h.selected()).toBeUndefined();
    expect(allSelected(container)).toEqual([F2, PIC]);
    h.setSelection([PIC]);
    flush();
    expect(h.selected()?.path).toBe(PIC);
    h.select(F10);
    flush();
    expect(paths()).toEqual([F10]);
    expect(h.selected()?.path).toBe(F10);
  });
});

describe('pointer', () => {
  it('click selects and double click opens', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const row = container.querySelector('[data-path="/d/pic.png"]') as HTMLElement;
    fireEvent.click(row);
    flush();
    expect(selected(container)).toBe('/d/pic.png');
    expect(mode()).toBe('browse');
    fireEvent.dblClick(row);
    expect(location.pathname + location.search).toBe('/d/pic.png?view');
  });

  it('tap opens on touch', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const row = container.querySelector('[data-path="/d/sub/"]') as HTMLElement;
    fireEvent.pointerDown(row, { pointerType: 'touch' });
    fireEvent.click(row);
    await settle();
    expect(path()).toBe('/d/sub/');
  });
});

const row = (c: HTMLElement, p: string) => c.querySelector<HTMLElement>(`[role=option][data-path="${p}"]`)!;
const link = (c: HTMLElement, p: string) => row(c, p).querySelector('a')!;
const click = (el: Element, init: MouseEventInit = {}) => {
  const ev = new MouseEvent('click', { bubbles: true, cancelable: true, ...init });
  el.dispatchEvent(ev);
  flush();
  return ev;
};
const rightClick = (el: Element) => {
  const ev = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 7, clientY: 9 });
  el.dispatchEvent(ev);
  flush();
  return ev;
};
const paths = () => browserHandle()!.selection().map((e) => e.path);
const menuItems = () => screen.queryAllByRole('menuitem').map((m) => m.textContent);
/** A text file's menu in a read-only share. */
const FILE_ITEMS = [
  'Open↵',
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

describe('multi-selection with a pointer', () => {
  it('mod+click adds and removes, starting from the entry clicked before', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    click(row(container, F2));
    click(row(container, PIC), { ctrlKey: true });
    expect(allSelected(container)).toEqual([F2, PIC]);
    click(row(container, SUB), { metaKey: true });
    expect(allSelected(container)).toEqual([SUB, F2, PIC]);
    click(row(container, F2), { ctrlKey: true });
    expect(allSelected(container)).toEqual([SUB, PIC]);
    expect(cursorRow(container)).toBe(F2);
    click(row(container, F10));
    expect(allSelected(container)).toEqual([F10]);
  });

  for (const v of ['list', 'grid'] as const) {
    it(`Shift+click selects the range from the last clicked entry in the ${v} view`, async () => {
      setView(v);
      const { container } = await mount(D, { lists: { [D]: basic() } });
      click(row(container, F2));
      click(row(container, PIC), { shiftKey: true });
      expect(allSelected(container)).toEqual([F2, F10, PIC]);
      click(row(container, SUB), { shiftKey: true });
      expect(allSelected(container)).toEqual([SUB, F2]);
      click(row(container, F10), { ctrlKey: true });
      click(row(container, PIC), { shiftKey: true });
      expect(allSelected(container)).toEqual([F10, PIC]);
    });

    it(`keeps a modified click on a name link from navigating in the ${v} view`, async () => {
      setView(v);
      const { container } = await mount(D, { lists: { [D]: basic() } });
      for (const init of [{ ctrlKey: true }, { metaKey: true }, { shiftKey: true }]) {
        expect(click(link(container, PIC), init).defaultPrevented).toBe(true);
        fireEvent.dblClick(link(container, PIC), init);
        expect(location.pathname + location.search).toBe(D);
      }
      // Alt+click stays the browser's: nothing here selects or cancels it.
      click(row(container, F2));
      expect(click(row(container, PIC), { altKey: true }).defaultPrevented).toBe(false);
      expect(allSelected(container)).toEqual([F2]);
    });

    it(`toggles from a checkbox without opening in the ${v} view`, async () => {
      setView(v);
      const { container } = await mount(D, { lists: { [D]: basic() } });
      const scroll = () => container.querySelector('.scroll')!;
      const box = (p: string) => row(container, p).querySelector<HTMLElement>('.chk')!;
      expect(box(PIC)).toHaveAttribute('aria-hidden', 'true');
      expect(box(PIC)).toHaveAttribute('tabindex', '-1');
      click(row(container, F2));
      expect(scroll()).not.toHaveAttribute('data-selecting');
      expect(box(F2)).toHaveClass('on');
      expect(box(PIC)).not.toHaveClass('on');
      click(box(PIC));
      expect(scroll()).toHaveAttribute('data-selecting');
      expect(allSelected(container)).toEqual([F2, PIC]);
      expect(box(PIC)).toHaveClass('on');
      click(box(SUB));
      expect(allSelected(container)).toEqual([SUB, F2, PIC]);
      click(box(SUB));
      expect(allSelected(container)).toEqual([F2, PIC]);
      fireEvent.dblClick(box(PIC));
      expect(location.pathname + location.search).toBe(D);
      const down = new MouseEvent('mousedown', { bubbles: true, cancelable: true });
      box(PIC).dispatchEvent(down);
      expect(down.defaultPrevented).toBe(true);
    });
  }

  for (const v of ['list', 'grid'] as const) {
    it(`deselects the one selected entry from its checkbox, mod+click or Space in the ${v} view`, async () => {
      setView(v);
      const { container } = await mount(D, { lists: { [D]: basic() } });
      const box = () => row(container, F10).querySelector<HTMLElement>('.chk')!;
      const nothing = () => {
        expect(allSelected(container)).toEqual([]);
        expect(container.querySelectorAll('[role=option].sel, .chk.on')).toHaveLength(0);
        expect(container.querySelector('.scroll')).not.toHaveAttribute('data-selecting');
        expect(container.querySelector('.foot .sp')).toBeNull();
        expect(paths()).toEqual([]);
        expect(browserHandle()!.selected()).toBeUndefined();
        expect(cursorRow(container)).toBe(F10);
      };
      for (const off of [() => click(box()), () => click(row(container, F10), { ctrlKey: true }), () => press(' ')]) {
        click(row(container, F10));
        expect(allSelected(container)).toEqual([F10]);
        off();
        nothing();
      }
    });
  }

  it('leaves nothing selected after the last picked entry is removed', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    click(row(container, F2));
    click(row(container, F10), { ctrlKey: true });
    click(row(container, F2), { ctrlKey: true });
    click(row(container, F10), { ctrlKey: true });
    expect(allSelected(container)).toEqual([]);
    expect(said(container)).toBe('Selection cleared');
    // The next pick starts alone.
    click(row(container, PIC), { ctrlKey: true });
    expect(allSelected(container)).toEqual([PIC]);
  });

  it('moves and opens from the cursor after a deselect, as with a selection', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    click(row(container, F2));
    press(' ');
    press('j');
    expect(allSelected(container)).toEqual([F10]);
    press(' ');
    press('Enter');
    expect(location.pathname + location.search).toBe(`${F10}?view`);
    go(D);
    await settle();
    expect(allSelected(container)).toEqual([F10]);
  });

  it('keeps a deselect through the hidden toggle with a #name in the URL', async () => {
    const lists = { [D]: basic() };
    const { container } = await mount(`${D}#pic.png`, { lists, hiddenLists: lists });
    expect(allSelected(container)).toEqual([PIC]);
    press(' ');
    fireEvent.click(screen.getByRole('button', { name: 'Show hidden files' }));
    await settle();
    expect(allSelected(container)).toEqual([]);
  });

  it('selects all from the header checkbox, shows mixed for some, and clears', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    const all = screen.getByRole('checkbox', { name: 'Select all' });
    expect(all).toHaveAttribute('aria-checked', 'false');
    click(row(container, F2));
    expect(all).toHaveAttribute('aria-checked', 'false');
    click(all);
    expect(all).toHaveAttribute('aria-checked', 'true');
    expect(allSelected(container)).toEqual(EVERY);
    click(row(container, PIC), { ctrlKey: true });
    expect(all).toHaveAttribute('aria-checked', 'mixed');
    click(all);
    expect(allSelected(container)).toEqual(EVERY);
    click(all);
    expect(all).toHaveAttribute('aria-checked', 'false');
    expect(allSelected(container)).toEqual([]);
    expect(cursorRow(container)).toBe(PIC);
    chip(/^Documents/);
    click(all);
    expect(paths()).toEqual([F2, F10]);
    expect(all).toHaveAttribute('aria-checked', 'true');
  });
});

describe('touch selection', () => {
  afterEach(() => {
    // A menu left an animation frame behind, which would stall the frames of later tests.
    if (vi.isFakeTimers()) vi.runOnlyPendingTimers();
    vi.useRealTimers();
  });

  const down = (el: Element, at = { clientX: 20, clientY: 20 }) =>
    fireEvent.pointerDown(el, { pointerType: 'touch', pointerId: 1, ...at });
  const up = (el: Element) => fireEvent.pointerUp(el, { pointerType: 'touch', pointerId: 1 });
  const tap = (el: Element) => {
    down(el);
    up(el);
    click(el);
  };
  const wait = (ms: number) => {
    vi.advanceTimersByTime(ms);
    flush();
  };
  const hold = (el: Element) => {
    down(el);
    wait(500);
  };
  async function setup(v: 'list' | 'grid' = 'list') {
    setView(v);
    const r = await mount(D, { lists: { [D]: basic() } });
    vi.useFakeTimers();
    return { ...r, el: (p: string) => row(r.container, p) };
  }

  it('toggles on a tap while anything is picked', async () => {
    const { el, container } = await setup();
    hold(el(F2));
    up(el(F2));
    click(el(F2));
    tap(el(PIC));
    expect(allSelected(container)).toEqual([F2, PIC]);
    // A double tap is two toggles, not an open.
    fireEvent.dblClick(el(PIC));
    expect(location.pathname + location.search).toBe(D);
    tap(el(PIC));
    tap(el(F2));
    expect(allSelected(container)).toEqual([]);
    // Nothing is picked any more, so a tap opens again.
    tap(el(PIC));
    expect(location.pathname + location.search).toBe(`${PIC}?view`);
  });

  for (const v of ['list', 'grid'] as const) {
    it(`picks the entry and opens its menu once on a long press in the ${v} view`, async () => {
      const { el, container } = await setup(v);
      down(el(PIC));
      wait(499);
      expect(menuRequest()).toBeNull();
      wait(1);
      const opened = menuRequest();
      expect(opened).toMatchObject({ target: { kind: 'entry', entry: { path: PIC } }, anchor: { x: 20, y: 20 } });
      expect(screen.getByRole('menu', { name: 'Actions for pic.png' })).toBeInTheDocument();
      expect(allSelected(container)).toEqual([PIC]);
      expect(container.querySelector('.scroll')).toHaveAttribute('data-selecting');
      // Android's own menu event for the same touch is dropped.
      expect(rightClick(el(PIC)).defaultPrevented).toBe(true);
      up(el(PIC));
      expect(click(el(PIC)).defaultPrevented).toBe(true);
      expect(menuRequest()).toBe(opened);
      expect(allSelected(container)).toEqual([PIC]);
      expect(location.pathname + location.search).toBe(D);
      // Only that one click is dropped.
      click(el(F2), { ctrlKey: true });
      expect(allSelected(container)).toEqual([F2, PIC]);
    });
  }

  it('takes a native menu event that comes before the timer as the long press', async () => {
    const { el, container } = await setup();
    down(el(PIC));
    wait(400);
    fireEvent.pointerCancel(el(PIC), { pointerType: 'touch', pointerId: 1 });
    expect(rightClick(el(PIC)).defaultPrevented).toBe(true);
    const opened = menuRequest();
    expect(opened).toMatchObject({ target: { entry: { path: PIC } }, anchor: { x: 7, y: 9 } });
    wait(500);
    expect(menuRequest()).toBe(opened);
    expect(allSelected(container)).toEqual([PIC]);
  });

  it('drops the click even when it lands somewhere else, and not a later one', async () => {
    const { el } = await setup();
    const onClick = vi.fn();
    const under = document.body.appendChild(document.createElement('button'));
    under.addEventListener('click', onClick);
    hold(el(PIC));
    click(under);
    expect(onClick).not.toHaveBeenCalled();
    hold(el(PIC));
    down(under);
    click(under);
    expect(onClick).toHaveBeenCalledOnce();
    under.remove();
  });

  for (const v of ['list', 'grid'] as const) {
    it(`refuses a native drag from a touch, which would end the press, in the ${v} view`, async () => {
      const { el } = await setup(v);
      const nativeDrag = () => {
        const ev = new Event('dragstart', { bubbles: true, cancelable: true });
        el(PIC).querySelector('a')!.dispatchEvent(ev);
        return ev.defaultPrevented;
      };
      down(el(PIC));
      expect(nativeDrag()).toBe(true);
      up(el(PIC));
      // The checkbox is no place for a press, nor for a drag.
      down(el(PIC).querySelector('.chk')!);
      expect(nativeDrag()).toBe(true);
      fireEvent.pointerDown(el(PIC), { pointerType: 'mouse', pointerId: 1 });
      expect(nativeDrag()).toBe(false);
    });
  }

  it('keeps a selection of several, and replaces one that the entry is not in', async () => {
    const { el, container } = await setup();
    click(el(F2));
    click(el(F10), { ctrlKey: true });
    hold(el(F10));
    expect(allSelected(container)).toEqual([F2, F10]);
    expect(screen.getByRole('menu', { name: 'Actions for 2 items' })).toBeInTheDocument();
    up(el(F10));
    click(el(F10));
    hold(el(PIC));
    expect(allSelected(container)).toEqual([PIC]);
    expect(screen.getByRole('menu', { name: 'Actions for pic.png' })).toBeInTheDocument();
    up(el(PIC));
    click(el(PIC));
  });

  it('is not a long press when the touch is short, moves or scrolls', async () => {
    const { el, container } = await setup();
    down(el(PIC));
    wait(300);
    up(el(PIC));
    wait(500);
    down(el(PIC));
    fireEvent.pointerMove(el(PIC), { pointerType: 'touch', pointerId: 1, clientX: 20, clientY: 31 });
    wait(500);
    down(el(PIC));
    fireEvent.pointerCancel(el(PIC), { pointerType: 'touch', pointerId: 1 });
    wait(500);
    down(el(PIC));
    fireEvent.scroll(container.querySelector('.scroll')!);
    wait(500);
    expect(menuRequest()).toBeNull();
    expect(allSelected(container)).toEqual([]);
    // A small drift is still a press.
    down(el(PIC));
    fireEvent.pointerMove(el(PIC), { pointerType: 'touch', pointerId: 1, clientX: 26, clientY: 26 });
    wait(500);
    expect(screen.getByRole('menu')).toBeInTheDocument();
    click(el(PIC));
  });

  it('opens the menu in a read-only listing, and swallows the click that follows', async () => {
    const { el, container } = await setup();
    hold(el(PIC));
    expect(allSelected(container)).toEqual([PIC]);
    expect(menuItems()).toEqual(FILE_ITEMS);
    expect(rightClick(el(PIC)).defaultPrevented).toBe(true);
    up(el(PIC));
    expect(click(el(PIC)).defaultPrevented).toBe(true);
    expect(location.pathname + location.search).toBe(D);
    expect(container.querySelector('.scroll')).toHaveAttribute('data-selecting');
  });
});

describe('right-click', () => {
  for (const v of ['list', 'grid'] as const) {
    it(`keeps a selection it is inside, and selects alone outside it, in the ${v} view`, async () => {
      setView(v);
      const { container } = await mount(D, { lists: { [D]: basic() } });
      click(row(container, SUB));
      click(row(container, F10), { shiftKey: true });
      expect(rightClick(row(container, F2)).defaultPrevented).toBe(true);
      expect(allSelected(container)).toEqual([SUB, F2, F10]);
      expect(screen.getByRole('menu', { name: 'Actions for 3 items' })).toBeInTheDocument();
      expect(menuItems()).toEqual(['Download', 'Copy command']);
      rightClick(row(container, PIC));
      expect(allSelected(container)).toEqual([PIC]);
      expect(container.querySelector('.scroll')).not.toHaveAttribute('data-selecting');
      expect(screen.getByRole('menu', { name: 'Actions for pic.png' })).toBeInTheDocument();
      expect(menuRequest()).toMatchObject({ anchor: { x: 7, y: 9 } });
    });
  }

  it('opens the menu without write mode, selecting the row', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    expect(rightClick(row(container, PIC)).defaultPrevented).toBe(true);
    expect(allSelected(container)).toEqual([PIC]);
    expect(menuItems()).toEqual(FILE_ITEMS);
    fireEvent.click(screen.getByRole('menuitem', { name: /^Open↵/ }));
    flush();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(location.pathname + location.search).toBe(`${PIC}?view`);
  });

  it("leaves Shift+right-click to the browser's own menu", async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    click(row(container, F2));
    for (const el of [row(container, PIC), container.querySelector('.scroll')!]) {
      const ev = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, shiftKey: true });
      el.dispatchEvent(ev);
      flush();
      expect(ev.defaultPrevented).toBe(false);
    }
    expect(screen.queryByRole('menu')).toBeNull();
    expect(allSelected(container)).toEqual([F2]);
  });

  it('closes the menu when the folder changes', async () => {
    const { container } = await mount(D, { lists: { [D]: basic(), '/d/sub/': listing('/d/sub/', []) } });
    rightClick(row(container, PIC));
    expect(screen.getByRole('menu')).toBeInTheDocument();
    go('/d/sub/');
    await settle();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(menuRequest()).toBeNull();
  });

  it('keeps a multi-selection through Esc, and the cursor still while open', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    click(row(container, F2));
    click(row(container, F10), { ctrlKey: true });
    rightClick(row(container, F2));
    for (const key of ['j', 'Escape']) {
      fireEvent.keyDown(document.activeElement!, { key });
      flush();
    }
    expect(screen.queryByRole('menu')).toBeNull();
    expect(allSelected(container)).toEqual([F2, F10]);
    expect(cursorRow(container)).toBe(F10);
  });
});

describe('the ⋯ button', () => {
  const more = (c: HTMLElement, p: string) => row(c, p).querySelector<HTMLButtonElement>('.more')!;
  /** A whole press, as a mouse sends it. */
  const tap = (el: Element) => {
    fireEvent.pointerDown(el, { pointerType: 'mouse', pointerId: 1 });
    fireEvent.pointerUp(el, { pointerType: 'mouse', pointerId: 1 });
    click(el);
  };

  for (const v of ['list', 'grid'] as const) {
    it(`is on every entry of the ${v} view, and opens its menu after selecting it`, async () => {
      setView(v);
      const { container } = await mount(D, { lists: { [D]: basic() } });
      for (const p of EVERY) {
        const name = p.replace(/\/$/, '').split('/').pop();
        expect(more(container, p)).toHaveAccessibleName(`Actions for ${name}`);
        expect(more(container, p)).toHaveAttribute('aria-haspopup', 'menu');
        expect(more(container, p)).toHaveAttribute('aria-expanded', 'false');
      }
      tap(more(container, PIC));
      expect(screen.getByRole('menu', { name: 'Actions for pic.png' })).toBeInTheDocument();
      expect(more(container, PIC)).toHaveAttribute('aria-expanded', 'true');
      expect(allSelected(container)).toEqual([PIC]);
      expect(location.pathname + location.search).toBe(D);
      fireEvent.dblClick(more(container, PIC));
      expect(location.pathname + location.search).toBe(D);
    });
  }

  for (const v of ['list', 'grid'] as const) {
    // A screen reader reads an option's content in order, so the button can't come before the name.
    // jsdom leaves the button out of the name it computes, so the order is what is checked.
    it(`comes after the name of an entry of the ${v} view`, async () => {
      setView(v);
      const { container } = await mount(D, { lists: { [D]: basic() } });
      for (const p of EVERY) {
        const order = link(container, p).compareDocumentPosition(more(container, p));
        expect(order & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      }
    });
  }

  it('closes its own menu when pressed again, and keeps the focus', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    tap(more(container, PIC));
    tap(more(container, PIC));
    expect(screen.queryByRole('menu')).toBeNull();
    expect(more(container, PIC)).toHaveAttribute('aria-expanded', 'false');
    expect(document.activeElement).toBe(more(container, PIC));
    // Another entry's button moves the menu there.
    tap(more(container, PIC));
    tap(more(container, F2));
    expect(screen.getByRole('menu', { name: 'Actions for file2.txt' })).toBeInTheDocument();
    expect(more(container, PIC)).toHaveAttribute('aria-expanded', 'false');
    // Esc puts focus back on the button that opened it.
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    flush();
    expect(document.activeElement).toBe(more(container, F2));
  });

  it('keeps Enter from opening the selected entry', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    const ev = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
    more(container, PIC).dispatchEvent(ev);
    flush();
    expect(ev.defaultPrevented).toBe(false);
    expect(location.pathname + location.search).toBe(D);
  });

  it('on one of several selected, opens the batch menu and keeps them', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    click(row(container, F2));
    click(row(container, F10), { ctrlKey: true });
    tap(more(container, F10));
    expect(screen.getByRole('menu', { name: 'Actions for 2 items' })).toBeInTheDocument();
    expect(allSelected(container)).toEqual([F2, F10]);
  });
});

describe('folder menu', () => {
  const FOLDER_GET = ['Download as…', 'Copy download command', 'Copy link', 'Details'];
  const onEmptyPart = (c: HTMLElement) => rightClick(c.querySelector('.scroll, [data-state=empty]')!);
  const pick = (name: RegExp) => {
    fireEvent.click(screen.getByRole('menuitem', { name }));
    flush();
  };

  for (const v of ['list', 'grid'] as const) {
    it(`opens on the empty part of the ${v} view, with Refresh and Select all`, async () => {
      setView(v);
      const { container, fn } = await mount(D, { lists: { [D]: basic() } });
      expect(onEmptyPart(container).defaultPrevented).toBe(true);
      expect(screen.getByRole('menu', { name: 'Actions for this folder' })).toBeInTheDocument();
      expect(menuItems()).toEqual([...FOLDER_GET, 'Refresh', 'Select allCtrl+A']);
      pick(/Refresh/);
      await settle();
      expect(listCalls(fn)).toHaveLength(2);
      onEmptyPart(container);
      pick(/Select all/);
      expect(allSelected(container)).toEqual(EVERY);
    });
  }

  it('has no Select all in an empty folder', async () => {
    const { container } = await mount(D, { lists: { [D]: listing(D, []) } });
    onEmptyPart(container);
    expect(menuItems()).toEqual([...FOLDER_GET, 'Refresh']);
  });

  it("opens nowhere in the README panel, which keeps the browser's own menu", async () => {
    const l = listing(D, [...basic().entries, entry(D, 'README.md', 'markdown', { size: 5 })]);
    const { container } = await mount(D, { lists: { [D]: l }, files: { '/d/README.md': '# Hi' } });
    const panel = container.querySelector('[data-readme]')!;
    expect(rightClick(panel).defaultPrevented).toBe(false);
    expect(screen.queryByRole('menu')).toBeNull();
  });
});

describe('opening the menu from the keyboard', () => {
  const nextFrame = async () => {
    await new Promise((r) => requestAnimationFrame(r));
    flush();
  };
  const keys = [
    ['Shift+F10', () => press('F10', { shiftKey: true })],
    ['the Menu key', () => press('ContextMenu')],
  ] as const;

  for (const [name, open] of keys) {
    it(`${name} opens the entry's menu, the batch menu or the folder's`, async () => {
      const { container } = await mount(D, { lists: { [D]: basic() } });
      const close = () => {
        fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
        flush();
      };
      open();
      expect(screen.getByRole('menu', { name: 'Actions for this folder' })).toBeInTheDocument();
      close();
      press('j');
      open();
      await nextFrame();
      expect(screen.getByRole('menu', { name: 'Actions for sub' })).toBeInTheDocument();
      expect(menuRequest()!.anchor).toEqual({ el: row(container, SUB) });
      close();
      shift('ArrowDown');
      open();
      await nextFrame();
      expect(screen.getByRole('menu', { name: 'Actions for 2 items' })).toBeInTheDocument();
      expect(allSelected(container)).toEqual([SUB, F2]);
    });
  }

  it('closes on a press on the row it is beside', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() } });
    press('j');
    press('ContextMenu');
    await nextFrame();
    fireEvent.pointerDown(row(container, SUB), { pointerType: 'mouse', pointerId: 1 });
    flush();
    expect(screen.queryByRole('menu')).toBeNull();
  });
});

describe('folder sizes', () => {
  it('fetches sizes only for rendered folder rows, at most 4 at a time', async () => {
    let active = 0;
    let peak = 0;
    const pending: (() => void)[] = [];
    const size = () =>
      new Promise<SizeResponse>((resolve) => {
        active++;
        peak = Math.max(peak, active);
        pending.push(() => {
          active--;
          resolve({ bytes: 2048, files: 1, partial: false });
        });
      });
    const { container, fn } = await mount(D, { lists: { [D]: listing(D, many(20_000, 20_000)) }, size });
    const rendered = container.querySelectorAll('.row.fold').length;
    expect(rendered).toBeGreaterThan(4);
    expect(rendered).toBeLessThan(200);
    expect(sizeCalls(fn)).toHaveLength(4);
    expect(container.querySelectorAll('.row.fold .spin').length).toBe(rendered);
    while (pending.length) {
      pending.splice(0).forEach((p) => p());
      await settle(2);
    }
    expect(peak).toBe(4);
    expect(sizeCalls(fn)).toHaveLength(rendered);
    const requested = new Set(sizeCalls(fn).map((u) => decodeURIComponent(new URL(u, 'http://x').searchParams.get('path')!)));
    const shown = new Set([...container.querySelectorAll('.row.fold')].map((r) => r.getAttribute('data-path')));
    expect(requested).toEqual(shown);
    expect(container.querySelector('.row.fold .c-size')).toHaveTextContent('2.0 KB');
  });

  it('marks a partial size with ≥ and caches results', async () => {
    const size = vi.fn(() => ({ bytes: 5 * 1024 * 1024, files: 9, partial: true }));
    const { container } = await mount(D, { lists: { [D]: basic() }, size });
    await settle();
    expect(container.querySelector('[data-path="/d/sub/"] .c-size')).toHaveTextContent('≥ 5.0 MB');
    // Switching to the grid shows the cached size without another request.
    fireEvent.click(screen.getByRole('button', { name: 'Grid view' }));
    await settle();
    expect(size).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-path="/d/sub/"] small')).toHaveTextContent('≥ 5.0 MB');
  });
});

describe('grid thumbnails', () => {
  it('uses lazy, async 256px thumbnails, and the raw URL for SVGs', async () => {
    setView('grid');
    const svg = entry(D, 'logo.svg', 'image', { mime: 'image/svg+xml' });
    const { container } = await mount(D, { lists: { [D]: listing(D, [...basic().entries, svg]) } });
    const img = container.querySelector('[data-path="/d/pic.png"] img')!;
    expect(img.getAttribute('src')).toBe('/__serv/thumb?path=/d/pic.png&size=256');
    expect(img).toHaveAttribute('loading', 'lazy');
    expect(img).toHaveAttribute('decoding', 'async');
    expect(container.querySelector('[data-path="/d/logo.svg"] img')).toHaveAttribute('src', '/d/logo.svg');
    // Text files and folders get their kind icon.
    expect(container.querySelector('[data-path="/d/file2.txt"] img')).toBeNull();
    expect(container.querySelector('[data-path="/d/sub/"] .thumb svg.glyph')).not.toBeNull();
  });

  it('falls back to the kind icon on error and remembers it', async () => {
    setView('grid');
    const { container, unmount } = await mount(D, { lists: { [D]: basic() } });
    const img = container.querySelector('[data-path="/d/pic.png"] img')!;
    fireEvent.error(img);
    flush();
    expect(container.querySelector('[data-path="/d/pic.png"] img')).toBeNull();
    expect(container.querySelector('[data-path="/d/pic.png"] .thumb svg.glyph')).not.toBeNull();
    unmount();
    const again = render(() => <Browser />);
    await settle();
    expect(again.container.querySelector('[data-path="/d/pic.png"]')).not.toBeNull();
    expect(again.container.querySelector('[data-path="/d/pic.png"] img')).toBeNull();
  });

  const withSong = () => listing(D, [...basic().entries, entry(D, 'song.mp3', 'audio')]);
  const SONG = '[data-path="/d/song.mp3"]';

  it('asks for audio cover art and keeps the icon underneath', async () => {
    setView('grid');
    const { container } = await mount(D, { lists: { [D]: withSong() } });
    expect(container.querySelector(`${SONG} img`)).toHaveAttribute('src', '/__serv/thumb?path=/d/song.mp3&size=256');
    expect(container.querySelector(`${SONG} .thumb svg.glyph`)).not.toBeNull();
    expect(container.querySelector(`${SONG} .thumb`)).toHaveClass('ico');
    expect(container.querySelector('[data-path="/d/pic.png"] .thumb svg.glyph')).toBeNull();
  });

  it('keeps the icon on an audio file without cover art and does not ask again', async () => {
    setView('grid');
    const { container, unmount } = await mount(D, { lists: { [D]: withSong() } });
    fireEvent.error(container.querySelector(`${SONG} img`)!);
    flush();
    expect(container.querySelector(`${SONG} img`)).toBeNull();
    expect(container.querySelector(`${SONG} .thumb svg.glyph`)).not.toBeNull();
    unmount();
    const again = render(() => <Browser />);
    await settle();
    expect(again.container.querySelector(`${SONG} .thumb svg.glyph`)).not.toBeNull();
    expect(again.container.querySelector(`${SONG} img`)).toBeNull();
  });

  it('does not ask for audio cover art without ffmpeg', async () => {
    setView('grid');
    const { container } = await mount(D, { lists: { [D]: withSong() }, info: { ...INFO, ffmpeg: false } });
    expect(container.querySelector(`${SONG} img`)).toBeNull();
    expect(container.querySelector(`${SONG} .thumb svg.glyph`)).not.toBeNull();
    expect(container.querySelector('[data-path="/d/pic.png"] img')).not.toBeNull();
  });

  it('skips thumbnails when info.thumbs is false', async () => {
    setView('grid');
    const { container } = await mount(D, { lists: { [D]: withSong() }, info: { ...INFO, thumbs: false } });
    expect(container.querySelector('img')).toBeNull();
  });
});

describe('virtualization', () => {
  it('renders fewer than 200 rows for 20,000 entries in the list', async () => {
    const { container } = await mount(D, { lists: { [D]: listing(D, many(20_000)) } });
    const n = container.querySelectorAll('[role=option]').length;
    expect(n).toBeGreaterThan(10);
    expect(n).toBeLessThan(200);
    expect(container.querySelector('.summary')).toHaveTextContent('20,000 items');
  });

  it('renders fewer than 200 tiles for 20,000 entries in the grid', async () => {
    setView('grid');
    const { container } = await mount(D, { lists: { [D]: listing(D, many(20_000)) } });
    const n = container.querySelectorAll('[role=option]').length;
    expect(n).toBeGreaterThan(10);
    expect(n).toBeLessThan(200);
  });
});

describe('inside the app shell', () => {
  it('puts the view, sort and hidden controls in the header, and the chips below it', async () => {
    const { App } = await import('../app/App');
    stubServer({ lists: { [D]: basic() } });
    go(D);
    const { container } = render(() => <App />);
    await settle();
    const actions = container.querySelector('.hdr-top .actions')!;
    expect(actions.querySelector('.bctl [aria-label="Grid view"]')).not.toBeNull();
    expect(container.querySelector('.hdr > .hdr-sub, .hdr > * > .hdr-sub')).not.toBeNull();
    expect(container.querySelector('.browser .bbar')).toBeNull();
    expect(rowPaths(container)).toHaveLength(4);
    // The viewer covers the browser; the header controls go away with it.
    go('/d/pic.png?view');
    await settle();
    expect(container.querySelector('.bctl')).toBeNull();
    expect(container.querySelector('.hdr-sub')).toBeNull();
  });

  // The header is removed while a file is viewed, so what comes back is a new element.
  it.each([
    ['closing a file opened from the folder', D],
    ['closing a file the page was loaded on', '/d/pic.png?view'],
  ])('puts the header controls in the new header after %s', async (_, start) => {
    const { App } = await import('../app/App');
    stubServer({ lists: { [D]: { ...basic(), can: ['upload', 'mkdir', 'edit'] } }, info: { ...INFO, writable: true } });
    go(start);
    const { container } = render(() => <App />);
    await settle();
    if (start === D) {
      go('/d/pic.png?view');
      await settle();
    }
    expect(container.querySelector('.hdr')).toBeNull();
    go(D);
    await settle();
    const actions = container.querySelector('.hdr-top .actions')!;
    expect(actions.querySelectorAll('.bctl')).toHaveLength(1);
    expect(actions.querySelectorAll('[data-write]')).toHaveLength(1);
    expect(container.querySelectorAll('[data-write]')).toHaveLength(1);
    expect(container.querySelector('.hdr .hdr-sub')).not.toBeNull();
    expect(container.querySelector('.browser .bbar')).toBeNull();
  });
});

describe('after slot', () => {
  const view = (C: typeof List | typeof Grid) =>
    render(() => (
      <C
        entries={() => basic().entries}
        cursorIndex={() => 0}
        isSelected={() => false}
        selecting={() => false}
        multiple={() => false}
        allChecked={() => 'false'}
        toggleAll={() => {}}
        select={() => {}}
        toggle={() => {}}
        selectTo={() => {}}
        contextSelect={() => {}}
        pressSelect={() => {}}
        menu={() => {}}
        open={() => {}}
        bind={() => {}}
        after={() => <p data-testid="after">marker</p>}
      />
    ));

  for (const [name, C] of [
    ['list', List],
    ['grid', Grid],
  ] as const) {
    it(`puts the ${name}'s slot inside .scroll, after the listbox and outside it`, () => {
      const { container } = view(C);
      const scroll = container.querySelector('.scroll')!;
      const marker = screen.getByTestId('after');
      const box = container.querySelector('[role=listbox]')!;
      expect(scroll).toContainElement(marker);
      expect(box).not.toContainElement(marker);
      expect(box.compareDocumentPosition(marker) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    });
  }

  it('wraps the list header and rows in one parent that is not .scroll', () => {
    const { container } = view(List);
    const lg = container.querySelector('.lg')!;
    const vlist = container.querySelector('.vlist')!;
    expect(lg.parentElement).toBe(vlist.parentElement);
    expect(lg.parentElement).not.toBe(container.querySelector('.scroll'));
  });
});

describe('readme', () => {
  const RM = '/d/README.md';
  const withReadme = () => listing(D, [...basic().entries, entry(D, 'README.md', 'markdown', { size: 20, mtime: 5 })]);
  const files = { [RM]: '# Hello\n\nSome [link](other.md).\n' };
  const panel = (c: HTMLElement) => c.querySelector<HTMLElement>('[data-readme]');
  const readmeCalls = (fn: ReturnType<typeof stubServer>) =>
    fn.mock.calls.map((c) => String(c[0])).filter((u) => u.endsWith('README.md'));

  // The first import pulls in markdown-it, DOMPurify and Shiki; keep that out of the timing.
  beforeAll(async () => {
    await import('../viewers/markdown/article');
  });

  for (const v of ['list', 'grid'] as const) {
    it(`shows the panel below the rows in ${v} view`, async () => {
      setView(v);
      const { container } = await mount(D, { lists: { [D]: withReadme() }, files });
      const p = panel(container)!;
      expect(p).not.toBeNull();
      const scroll = container.querySelector('.scroll')!;
      const box = container.querySelector('[role=listbox]')!;
      expect(scroll).toContainElement(p);
      expect(box).not.toContainElement(p);
      expect(box.compareDocumentPosition(p) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      await settle();
      expect(p.querySelector('h1')?.textContent).toBe('Hello');
    });
  }

  it('shows no panel and makes no extra request without a README', async () => {
    const { container, fn } = await mount(D, { lists: { [D]: basic() }, files });
    expect(panel(container)).toBeNull();
    expect(readmeCalls(fn)).toHaveLength(0);
  });

  it('shows no panel with info.readme false, and none before info resolves', async () => {
    const off = await mount(D, { lists: { [D]: withReadme() }, files, info: { ...INFO, readme: false } });
    expect(panel(off.container)).toBeNull();
    expect(readmeCalls(off.fn)).toHaveLength(0);
    off.unmount();
    vi.unstubAllGlobals();
    resetAll();

    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const real = stubServer({ lists: { [D]: withReadme() }, files });
    const fn = vi.fn(async (u: RequestInfo | URL, init?: RequestInit) => {
      if (String(u).startsWith('/__serv/api/info')) await gate;
      return real(u, init);
    });
    vi.stubGlobal('fetch', fn);
    go(D);
    const { container } = render(() => <Browser />);
    await settle();
    expect(rowPaths(container)).toContain(RM);
    expect(panel(container)).toBeNull();
    expect(readmeCalls(fn)).toHaveLength(0);
    release();
    await settle();
    expect(panel(container)).not.toBeNull();
  });

  it('follows the listing for hidden files', async () => {
    const { container } = await mount(D, { lists: { [D]: basic() }, hiddenLists: { [D]: withReadme() }, files });
    expect(panel(container)).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Show hidden files' }));
    await settle();
    expect(panel(container)).not.toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Hide hidden files' }));
    await settle();
    expect(panel(container)).toBeNull();
  });

  it('keeps the panel when a type filter hides the README row', async () => {
    const l = listing(D, [...withReadme().entries, entry(D, 'pic.jpg', 'image', { mime: 'image/jpeg' })]);
    const { container } = await mount(D, { lists: { [D]: l }, files });
    fireEvent.click(screen.getByRole('button', { name: /^Images/ }));
    flush();
    expect(rowPaths(container)).not.toContain(RM);
    expect(panel(container)).not.toBeNull();
  });

  it('shows no panel for the empty and 404 states', async () => {
    const empty = await mount(D, { lists: { [D]: listing(D, []) }, files });
    expect(panel(empty.container)).toBeNull();
    empty.unmount();
    resetAll();
    const missing = await mount(D, { lists: { [D]: 404 }, files });
    expect(panel(missing.container)).toBeNull();
  });

  it('does not fetch the README while the viewer is open over the browser, only on the way back', async () => {
    const { container, fn } = await mount('/d/pic.png?view', { lists: { [D]: withReadme() }, files });
    expect(mode()).toBe('view');
    expect(readmeCalls(fn)).toHaveLength(0);
    go(D);
    await settle();
    expect(readmeCalls(fn)).toHaveLength(1);
    expect(panel(container)!.querySelector('h1')?.textContent).toBe('Hello');
  });

  it('makes no second README request when refresh() finds it unchanged', async () => {
    const { fn } = await mount(D, { lists: { [D]: withReadme() }, files });
    expect(readmeCalls(fn)).toHaveLength(1);
    await browserHandle()!.refresh();
    await settle();
    expect(readmeCalls(fn)).toHaveLength(1);
  });

  describe('a README link to a sibling file', () => {
    const big = () =>
      listing(D, [...many(5000), entry(D, 'README.md', 'markdown', { size: 20, mtime: 5 }), entry(D, 'zdir', 'directory')]);
    const bigFiles = { [RM]: '[far](f4999.png) [dir](zdir) [up](f0.png)' };

    async function setup() {
      // jsdom has no scroll height; the virtualizer clamps scrolls to it.
      vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(5000 * 42 + 36);
      const r = await mount(D, { lists: { [D]: big() }, files: bigFiles });
      const scroller = r.container.querySelector('.scroll') as HTMLElement;
      const spy = vi.fn((o: ScrollToOptions) => {
        scroller.scrollTop = o.top ?? 0;
        scroller.dispatchEvent(new Event('scroll'));
      });
      scroller.scrollTo = spy as unknown as typeof scroller.scrollTo;
      return { ...r, spy };
    }

    it('selects the file without scrolling the listing, now or when the viewer closes', async () => {
      const { spy } = await setup();
      fireEvent.click(screen.getByText('far'));
      await settle();
      expect(mode()).toBe('view');
      expect(selection()).toBe('/d/f4999.png');
      go(D);
      await settle();
      expect(mode()).toBe('browse');
      expect(selection()).toBe('/d/f4999.png');
      expect(spy).not.toHaveBeenCalled();
    });

    it('scrolls to the selection again for keyboard moves afterwards', async () => {
      const { spy } = await setup();
      fireEvent.click(screen.getByText('far'));
      await settle();
      go(D);
      await settle();
      press('g');
      await settle();
      expect(selection()).toBe('/d/zdir/');
      expect(spy).toHaveBeenCalled();
    });
  });

  it('Enter on a focused README link does not open the selected row', async () => {
    const { container } = await mount(D, { lists: { [D]: withReadme() }, files });
    const a = panel(container)!.querySelector<HTMLAnchorElement>('article a[href]')!;
    expect(a).not.toBeNull();
    const before = location.pathname + location.search;
    a.focus();
    const ev = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
    a.dispatchEvent(ev);
    flush();
    expect(ev.defaultPrevented).toBe(false);
    expect(location.pathname + location.search).toBe(before);
  });
});

describe('wording with several served folders', () => {
  it('gives an empty top level its own text', async () => {
    const { container } = await mount('/', { lists: { '/': listing('/', []) }, info: MULTI_INFO });
    const state = container.querySelector('[data-state=empty]') as HTMLElement;
    expect(state.textContent).toContain('No folders to show');
    expect(state.textContent).toContain('None of the served folders is available to you.');
    expect(state.textContent).not.toContain('New files show up here');
    expect(state.querySelector('button')).toBeNull();
  });

  it('keeps the usual text for an empty folder in a root', async () => {
    const { container } = await mount('/Videos/', { lists: { '/Videos/': listing('/Videos/', []) }, info: MULTI_INFO });
    const state = container.querySelector('[data-state=empty]') as HTMLElement;
    expect(state.textContent).toContain('This folder is empty');
    expect(state.textContent).toContain('New files show up here');
    expect(state.querySelector('button')).toHaveTextContent('Show hidden files');
  });

  it('does not suggest a different root on 403', async () => {
    const { container } = await mount('/Videos/private/', { lists: { '/Videos/private/': 403 }, info: MULTI_INFO });
    const state = container.querySelector('[data-state=forbidden]') as HTMLElement;
    expect(state.textContent).toContain("Change the folder's permissions on the host.");
    expect(state.textContent).not.toContain('different root');
  });

  it('shows none of it with a single root', async () => {
    const { container } = await mount('/', { lists: { '/': listing('/', []) } });
    const state = container.querySelector('[data-state=empty]') as HTMLElement;
    expect(state.textContent).toContain('This folder is empty');
    expect(state.textContent).toContain('New files show up here when you reload.');
    expect(state.querySelector('button')).toHaveTextContent('Show hidden files');
  });

  it('keeps the different-root advice on 403 with a single root', async () => {
    const { container } = await mount('/a/private/', { lists: { '/a/private/': 403 } });
    const state = container.querySelector('[data-state=forbidden]') as HTMLElement;
    expect(state.textContent).toContain('on the host, or start serv with a different root.');
  });
});
