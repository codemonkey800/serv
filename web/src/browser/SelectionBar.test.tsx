import { fireEvent, render, screen, within } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Browser } from '.';
import type { Entry, Op, SizeResponse } from '../api/types';
import { toastItems, dismissToast } from '../lib/toast';
import { openSave } from '../save';
import { registerBatchActions, type BatchContext } from './batch';
import { setShowHidden, setView } from './order';
import { SelectionBar } from './SelectionBar';
import { sizes } from './sizes';
import {
  entry,
  fakeLayout,
  go,
  INFO,
  listing,
  press,
  resetAll,
  settle,
  stubSaveSupport,
  stubServer,
  type Routes,
} from './testutil';

vi.mock('../save', async (orig) => ({ ...(await orig<typeof import('../save')>()), openSave: vi.fn() }));

const D = '/d/';
const SIZE: SizeResponse = { bytes: 100, files: 1, partial: false };
const basic = () => [
  entry(D, 'a.txt', 'text', { size: 30 }),
  entry(D, 'b c.txt', 'text', { size: 10 }),
  entry(D, 'sub', 'directory'),
];

let restoreLayout: () => void;
beforeEach(() => {
  resetAll();
  restoreLayout = fakeLayout();
  for (const t of toastItems()) dismissToast(t.id);
  vi.mocked(openSave).mockReset();
});
afterEach(() => {
  restoreLayout();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.querySelector('iframe')?.remove();
});

async function mount(opts: { entries?: Entry[]; can?: Op[]; size?: Routes['size'] } = {}) {
  const fn = stubServer({
    lists: { [D]: listing(D, opts.entries ?? basic(), opts.can ?? ['read']) },
    size: opts.size ?? (() => SIZE),
  });
  go(D);
  const r = render(() => <Browser />);
  await settle();
  return { ...r, fn };
}

const selectAll = () => press('a', { ctrlKey: true });
const bar = () => screen.queryByRole('toolbar', { name: 'Selection' });
const inBar = () => within(bar()!);
const summary = () => bar()!.querySelector('.summary')!.textContent!.replace(/\s+/g, ' ');
const chips = () => screen.queryByRole('group', { name: 'Filter by type' });
const tap = (el: Element) => {
  fireEvent.click(el);
  flush();
};
const choose = (button: string, choice: string) => {
  tap(inBar().getByRole('button', { name: button }));
  tap(bar()!.querySelector(`[data-choice="${choice}"]`)!);
};

describe('the selection bar', () => {
  it("takes the filter row's place once two entries are selected", async () => {
    await mount();
    press('j');
    expect(bar()).toBeNull();
    expect(chips()).not.toBeNull();
    press('ArrowDown', { shiftKey: true });
    expect(bar()).not.toBeNull();
    expect(chips()).toBeNull();
    expect(summary()).toContain('2 selected');
    press('ArrowUp', { shiftKey: true });
    expect(bar()).toBeNull();
    expect(chips()).not.toBeNull();
  });

  for (const v of ['list', 'grid'] as const) {
    it(`adds file sizes and folder sizes in the ${v} view`, async () => {
      setView(v);
      await mount();
      selectAll();
      await settle();
      expect(summary()).toBe('3 selected · 140 B');
    });
  }

  it('shows a lower bound while a folder size is pending', async () => {
    // Answers only the abort on unmount, so the shared queue isn't left busy.
    const size: Routes['size'] = (_, signal) =>
      new Promise((_, reject) => signal!.addEventListener('abort', () => reject(new DOMException('', 'AbortError'))));
    await mount({ size });
    selectAll();
    await settle();
    expect(summary()).toBe('3 selected · ≥ 40 B');
  });

  it('shows a lower bound for a partial or a failed folder size', async () => {
    await mount({ size: () => ({ ...SIZE, partial: true }) });
    selectAll();
    await settle();
    expect(summary()).toBe('3 selected · ≥ 140 B');
    document.body.innerHTML = '';
    resetAll();
    await mount({
      size: () => {
        throw new Error('walk failed');
      },
    });
    selectAll();
    await settle();
    expect(summary()).toBe('3 selected · ≥ 40 B');
  });

  it('asks for no sizes past 50 selected folders', async () => {
    const want = vi.spyOn(sizes, 'want');
    const folders = Array.from({ length: 51 }, (_, i) => entry(D, `dir${i}`, 'directory'));
    render(() => <SelectionBar dir={D} entries={[...folders, entry(D, 'a', 'text', { size: 7 })]} can={['read']} />);
    await settle();
    expect(summary()).toBe('52 selected · ≥ 7 B');
    expect(want).not.toHaveBeenCalled();
  });

  it('asks only for folders that join the selection, and releases the ones that leave', async () => {
    const releases = new Map<string, ReturnType<typeof vi.fn>>();
    const want = vi.spyOn(sizes, 'want').mockImplementation((p) => {
      const release = vi.fn();
      releases.set(p, release);
      return release;
    });
    const [a, b, c] = ['a', 'b', 'c'].map((n) => entry(D, n, 'directory'));
    const [list, setList] = createSignal([a, b]);
    const r = render(() => <SelectionBar dir={D} entries={list()} can={['read']} />);
    await settle();
    expect(want.mock.calls.map((x) => x[0])).toEqual([a.path, b.path]);
    setList([b, c]);
    await settle();
    expect(want.mock.calls.map((x) => x[0])).toEqual([a.path, b.path, c.path]);
    expect(releases.get(a.path)).toHaveBeenCalledOnce();
    expect(releases.get(b.path)).not.toHaveBeenCalled();
    r.unmount();
    expect(releases.get(b.path)).toHaveBeenCalledOnce();
    expect(releases.get(c.path)).toHaveBeenCalledOnce();
  });

  it('clears the selection, cursor entry included, and brings the filter row back', async () => {
    const { container } = await mount();
    press('j');
    selectAll();
    tap(inBar().getByRole('button', { name: 'Clear selection' }));
    expect(bar()).toBeNull();
    expect(chips()).not.toBeNull();
    expect(container.querySelectorAll('[aria-selected=true]')).toHaveLength(0);
  });

  it('offers no download or copy without read', async () => {
    await mount({ can: [] });
    selectAll();
    expect(inBar().getAllByRole('button').map((b) => b.getAttribute('aria-label'))).toEqual(['Clear selection']);
  });

  it('closes a choice menu on Esc and keeps the selection', async () => {
    await mount();
    selectAll();
    const button = inBar().getByRole('button', { name: 'Download' });
    tap(button);
    expect(button).toHaveAttribute('aria-expanded', 'true');
    fireEvent.keyDown(screen.getByRole('menu', { name: 'Download' }), { key: 'Escape' });
    flush();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(document.activeElement).toBe(button);
    expect(summary()).toContain('3 selected');
  });

  it("shows another provider's action and runs it with the selected entries", async () => {
    const run = vi.fn();
    registerBatchActions(() => [{ id: 'delete', label: 'Delete', icon: 'trash', kbd: 'Del', danger: true, run }], 10);
    await mount();
    selectAll();
    const button = inBar().getByRole('button', { name: 'Delete' });
    expect(button).toHaveClass('dng');
    expect(button).toHaveAttribute('title', 'Delete (Del)');
    // After the browser's own.
    expect(inBar().getAllByRole('button').map((b) => b.getAttribute('aria-label'))).toEqual([
      'Download',
      'Copy command',
      'Delete',
      'Clear selection',
    ]);
    tap(button);
    const ctx: BatchContext = run.mock.calls[0][0];
    expect(ctx.dir).toBe(D);
    expect(ctx.can).toEqual(['read']);
    expect(ctx.entries.map((e) => e.name)).toEqual(['sub', 'a.txt', 'b c.txt']);
  });

  it('shows below the app header, where the chips were', async () => {
    const { App } = await import('../app/App');
    stubServer({ lists: { [D]: listing(D, basic()) } });
    go(D);
    const { container } = render(() => <App />);
    await settle();
    selectAll();
    expect(container.querySelector('.hdr')!.contains(bar())).toBe(true);
    expect(chips()).toBeNull();
    press('Escape');
    expect(bar()).toBeNull();
    expect(container.querySelector('.hdr')!.contains(chips())).toBe(true);
  });
});

describe('saving the selection to Photos', () => {
  const photos = () => [entry(D, 'a.jpg', 'image', { size: 30 }), entry(D, 'b.png', 'image', { size: 10 })];

  it('has a button after Download that saves the selected photos', async () => {
    stubSaveSupport();
    await mount({ entries: photos() });
    selectAll();
    expect(inBar().getAllByRole('button').map((b) => b.getAttribute('aria-label'))).toEqual([
      'Download',
      'Save to Photos',
      'Copy command',
      'Clear selection',
    ]);
    const button = inBar().getByRole('button', { name: 'Save to Photos' });
    expect(button).not.toHaveAttribute('aria-haspopup');
    tap(button);
    expect(openSave).toHaveBeenCalledOnce();
    const request = vi.mocked(openSave).mock.calls[0][0];
    expect(request.items.map((i) => i.name)).toEqual(['a.jpg', 'b.png']);
    expect(request.skipped).toBe(0);
  });

  it('has none when nothing selected can go to Photos', async () => {
    stubSaveSupport();
    await mount();
    selectAll();
    expect(inBar().getByRole('button', { name: 'Download' })).toBeInTheDocument();
    expect(inBar().queryByRole('button', { name: 'Save to Photos' })).toBeNull();
  });
});

describe('downloading the selection', () => {
  const clicks = () => {
    const links: { href: string | null; download: string | null }[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
      links.push({ href: this.getAttribute('href'), download: this.getAttribute('download') });
    });
    return links;
  };
  const submits = () => {
    const forms: { action: string | null; method: string; target: string; fields: [string, string][] }[] = [];
    vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(function (this: HTMLFormElement) {
      forms.push({
        action: this.getAttribute('action'),
        method: this.method,
        target: this.target,
        fields: [...this.querySelectorAll('input')].map((i) => [i.name, i.value]),
      });
    });
    return forms;
  };
  const long = () => Array.from({ length: 60 }, (_, i) => entry(D, `${'x'.repeat(40)} ${i}.txt`));

  it.each([
    ['zip', ''],
    ['tar', '&format=tar'],
    ['tar.gz', '&format=tar.gz'],
  ])('clicks a link for a short selection as %s', async (format, query) => {
    const links = clicks();
    const forms = submits();
    await mount();
    selectAll();
    choose('Download', format);
    expect(links).toEqual([
      { href: `/__serv/download?path=/d/${query}&name=sub&name=a.txt&name=b%20c.txt`, download: '' },
    ]);
    expect(forms).toEqual([]);
    expect(document.querySelector('a[download]')).toBeNull();
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('posts a form into one hidden frame for a long selection', async () => {
    const links = clicks();
    const forms = submits();
    const entries = long();
    await mount({ entries });
    selectAll();
    choose('Download', 'tar');
    choose('Download', 'zip');
    await settle();
    expect(links).toEqual([]);
    expect(forms[0]).toEqual({
      action: '/__serv/download',
      method: 'post',
      target: 'serv-download',
      fields: [['path', D], ['format', 'tar'], ...entries.map((e) => ['name', e.name])],
    });
    expect(forms[1].fields[1]).toEqual(['name', entries[0].name]);
    expect(document.querySelectorAll('iframe[name="serv-download"]')).toHaveLength(1);
    expect(document.querySelector('iframe')!.hidden).toBe(true);
    expect(document.querySelector('form')).toBeNull();
    // The frame's own first load says nothing.
    expect(toastItems()).toEqual([]);
  });

  it('says why instead of asking, for a long selection with a line break in a name', async () => {
    const links = clicks();
    const forms = submits();
    await mount({ entries: [...long(), entry(D, 'two\nlines.txt')] });
    selectAll();
    choose('Download', 'zip');
    expect(links).toEqual([]);
    expect(forms).toEqual([]);
    expect(toastItems().map((t) => [t.kind, t.message])).toEqual([['error', expect.stringContaining('line break')]]);
  });

  it.each([
    ['{"error":"busy","message":"too many downloads"}', 'too many downloads'],
    ['<h1>Bad gateway</h1>', "Couldn't start the download"],
  ])('reports what loads in the frame: %s', async (text, message) => {
    submits();
    await mount({ entries: long() });
    selectAll();
    choose('Download', 'zip');
    await settle();
    const frame = document.querySelector('iframe')!;
    Object.defineProperty(frame, 'contentDocument', {
      configurable: true,
      value: { URL: 'http://localhost/__serv/download', body: { textContent: text } },
    });
    fireEvent.load(frame);
    flush();
    expect(toastItems().map((t) => [t.kind, t.message])).toEqual([['error', message]]);
  });
});

describe('copying the download command', () => {
  const clipboard = (writeText = vi.fn(async () => {})) => {
    vi.stubGlobal('isSecureContext', true);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    return writeText;
  };

  it('writes the curl command before the click ends, and says so', async () => {
    const writeText = clipboard();
    await mount();
    selectAll();
    tap(inBar().getByRole('button', { name: 'Copy command' }));
    expect(screen.getAllByRole('menuitem').map((m) => m.textContent)).toEqual([
      'curl.zip',
      'curl.tar',
      'curl.tar.gz',
      'wgetrecursive',
    ]);
    tap(bar()!.querySelector('[data-choice="curl-tar"]')!);
    expect(writeText).toHaveBeenCalledExactlyOnceWith(
      `curl -fL -o 'd.tar' -d 'path=/d/&format=tar&name=sub&name=a.txt&name=b%20c.txt' '${location.origin}/__serv/download'`,
    );
    await settle();
    expect(toastItems().map((t) => t.message)).toEqual(['Command copied']);
  });

  it('writes the wget command with the hidden files that are shown', async () => {
    const writeText = clipboard();
    setShowHidden(true);
    await mount();
    selectAll();
    choose('Copy command', 'wget');
    const at = location.origin;
    expect(writeText.mock.calls[0]).toEqual([
      expect.stringContaining(`wget -N -P 'd' '${at}/d/a.txt' '${at}/d/b%20c.txt' ; wget -r `),
    ]);
    expect(writeText.mock.calls[0]).toEqual([expect.stringContaining(`-P 'd' '${at}/d/sub/?raw&hidden=1'`)]);
  });

  it('says when the command could not be copied', async () => {
    clipboard(vi.fn(async () => Promise.reject(new Error('denied'))));
    await mount();
    selectAll();
    choose('Copy command', 'curl-zip');
    await settle();
    expect(toastItems().map((t) => t.message)).toEqual(['Could not copy the command']);
  });

  it('includes the login prompt and the root name from info', async () => {
    const writeText = clipboard();
    stubServer({ info: { ...INFO, auth: true, rootName: 'media' }, lists: { '/': listing('/', [entry('/', 'a'), entry('/', 'b')]) } });
    go('/');
    render(() => <Browser />);
    await settle();
    selectAll();
    choose('Copy command', 'curl-zip');
    expect(writeText.mock.calls[0]).toEqual([expect.stringMatching(/^curl -fL -u USER -o 'media\.zip' -d /)]);
  });
});
