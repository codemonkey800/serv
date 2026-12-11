import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { listings } from '../api/cache';
import type { Entry, Info, Op } from '../api/types';
import { mode, path } from '../app/router';
import { Browser } from '../browser';
import { entry, fakeLayout, go, INFO, listing, press, resetAll, settle, stubServer } from '../browser/testutil';
import { ToastHost } from '../lib/toast';
import { WriteLayer } from '.';
import type { BrowserHandle } from '../browser/hooks';
import { pasteName, savePaste, timestampName } from './paste';

const D = '/d/';
const BOTH: Op[] = ['read', 'upload', 'mkdir'];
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

const touch = () =>
  vi.stubGlobal('matchMedia', (q: string) => ({
    matches: q === '(pointer: coarse)',
    addEventListener() {},
    removeEventListener() {},
  }));

interface Put {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: string;
}

const readBlob = (b: Blob) =>
  new Promise<string>((ok, bad) => {
    const r = new FileReader();
    r.onload = () => ok(String(r.result));
    r.onerror = () => bad(r.error);
    r.readAsText(b);
  });

/**
 * A fake server for one folder. A `PUT` to the upload route records the request and adds the file;
 * `answer` makes it reply with an error instead, and `numbered` renames a taken name like the real route.
 */
async function mount(opts: { can?: Op[]; info?: Partial<Info>; entries?: Entry[] } = {}) {
  const entries: Entry[] = opts.entries ?? [entry(D, 'a.txt', 'text', { size: 10 }), entry(D, 'notes.txt', 'text', { size: 5 })];
  const info = { ...INFO, writable: true, ...opts.info };
  const lists: Parameters<typeof stubServer>[0]['lists'] = {};
  const sync = () => (lists[D] = listing(D, entries, opts.can ?? BOTH));
  sync();
  const base = stubServer({ info, lists, files: { '/d/a.txt': 'a' } });
  const puts: Put[] = [];
  const state = {
    fail: null as null | { status: number; error: string; message: string },
    /** When set, an upload waits for it before it is answered. */
    gate: null as null | Promise<void>,
  };
  let listFetches = 0;
  const json = (b: unknown, status = 200) =>
    new Response(JSON.stringify(b), { status, headers: { 'Content-Type': 'application/json' } });
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = new URL(String(input), 'http://x');
      if (u.pathname === '/__serv/api/fs/upload') {
        puts.push({
          url: String(input),
          method: init?.method ?? 'GET',
          headers: { ...(init?.headers as Record<string, string>) },
          body: await readBlob(init!.body as Blob),
        });
        if (state.gate) await state.gate;
        if (state.fail) {
          const f = state.fail;
          state.fail = null;
          return json({ error: f.error, message: f.message }, f.status);
        }
        let name = u.searchParams.get('name')!;
        for (let n = 1; entries.some((e) => e.name === name); n++) name = name.replace(/( \(\d+\))?(\.txt)$/, ` (${n})$2`);
        const e = entry(D, name, 'text', { size: puts[puts.length - 1].body.length });
        entries.push(e);
        sync();
        return json(e);
      }
      if (u.pathname === '/__serv/api/list') listFetches++;
      return base(input, init);
    }),
  );
  go(D);
  const r = render(() => (
    <div class="app">
      <div class="hdr-top">
        <span class="actions" />
      </div>
      <Browser />
      <WriteLayer />
      <ToastHost />
    </div>
  ));
  await settle();
  return { ...r, puts, state, listFetches: () => listFetches };
}

const openBtn = () => screen.queryByRole('button', { name: 'New paste' });
const dlg = () => screen.queryByRole('dialog', { name: 'New paste' });
const textBox = () => screen.getByRole('textbox', { name: 'Text' }) as HTMLTextAreaElement;
const nameBox = () => screen.getByRole('textbox', { name: 'File name' }) as HTMLInputElement;
const type = (el: HTMLInputElement | HTMLTextAreaElement, v: string) => {
  el.value = v;
  fireEvent.input(el);
  flush();
};
const save = () => screen.getByRole('button', { name: 'Save paste' }) as HTMLButtonElement;
const submit = async () => {
  fireEvent.click(save());
  await settle();
};
const TEXT = 'héllo — wörld\nsecond line';

describe('paste names', () => {
  it('timestampName is local time and zero-padded', () => {
    expect(timestampName(new Date(2026, 11, 10, 14, 32, 5))).toBe('paste-2026-12-10-143205.txt');
    expect(timestampName(new Date(2026, 0, 2, 3, 4, 5))).toBe('paste-2026-01-02-030405.txt');
  });

  it('pasteName always ends in .txt', () => {
    const f = 'paste-x.txt';
    expect(pasteName('', f)).toBe(f);
    expect(pasteName('   ', f)).toBe(f);
    expect(pasteName('notes', f)).toBe('notes.txt');
    expect(pasteName('notes.txt', f)).toBe('notes.txt');
    expect(pasteName('NOTES.TXT', f)).toBe('NOTES.TXT');
    expect(pasteName('a.md', f)).toBe('a.md.txt');
    expect(pasteName('  notes  ', f)).toBe('notes.txt');
  });
});

describe('New paste', () => {
  it('is offered with upload, and not without it or when the server is read-only', async () => {
    const a = await mount({ can: ['read', 'upload'] });
    expect(openBtn()).not.toBeNull();
    a.unmount();
    resetAll();
    const b = await mount({ can: ['read', 'mkdir'] });
    expect(openBtn()).toBeNull();
    b.unmount();
    resetAll();
    await mount({ info: { writable: false } });
    expect(openBtn()).toBeNull();
  });

  it('Shift+P opens it only with upload, and not in the viewer', async () => {
    const a = await mount({ can: ['read', 'mkdir'] });
    press('P', { shiftKey: true });
    expect(dlg()).toBeNull();
    a.unmount();
    resetAll();
    await mount();
    go('/d/a.txt?view');
    await settle();
    expect(mode()).toBe('view');
    press('P', { shiftKey: true });
    expect(dlg()).toBeNull();
    go(D);
    await settle();
    press('P', { shiftKey: true });
    expect(dlg()).not.toBeNull();
    expect(document.activeElement).toBe(textBox());
  });

  it('saves with no name under the time, exactly as typed, and opens the file', async () => {
    const { puts, listFetches } = await mount();
    const before = listFetches();
    fireEvent.click(openBtn()!);
    flush();
    expect(save().disabled).toBe(true);
    expect(nameBox().placeholder).toMatch(/^paste-\d{4}-\d\d-\d\d-\d{6}\.txt$/);
    type(textBox(), TEXT);
    expect(save().disabled).toBe(false);
    const placeholder = nameBox().placeholder;
    await submit();
    expect(puts).toHaveLength(1);
    expect(puts[0].method).toBe('PUT');
    expect(puts[0].url).toBe(`/__serv/api/fs/upload?path=/d/&name=${placeholder}&onConflict=rename`);
    expect(puts[0].headers['X-Serv-Write']).toBe('1');
    expect(puts[0].body).toBe(TEXT);
    expect(dlg()).toBeNull();
    expect(mode()).toBe('view');
    expect(path()).toBe(`/d/${placeholder}`);
    expect(listFetches()).toBeGreaterThan(before);
  });

  it('adds .txt to a typed name', async () => {
    const { puts } = await mount();
    fireEvent.click(openBtn()!);
    flush();
    type(textBox(), 'x');
    type(nameBox(), 'todo');
    expect(screen.getByText('Saves as “todo.txt”.')).toBeTruthy();
    await submit();
    expect(puts[0].url).toContain('name=todo.txt&');
  });

  it('says a taken name is numbered, saves it, and toasts the final name', async () => {
    const { puts } = await mount();
    fireEvent.click(openBtn()!);
    flush();
    type(textBox(), 'x');
    type(nameBox(), 'notes');
    expect(screen.getByText('“notes.txt” is taken, so this is saved as a numbered copy.')).toBeTruthy();
    await submit();
    expect(puts[0].url).toContain('name=notes.txt&');
    expect(mode()).toBe('view');
    expect(path()).toBe('/d/notes (1).txt');
    expect(screen.getByText('Saved as “notes (1).txt”.')).toBeTruthy();
  });

  it('refuses a name with a slash and sends nothing', async () => {
    const { puts } = await mount();
    fireEvent.click(openBtn()!);
    flush();
    type(textBox(), 'x');
    type(nameBox(), 'a/b');
    expect(screen.getByText("Slashes aren't allowed.")).toBeTruthy();
    expect(save().disabled).toBe(true);
    fireEvent.submit(dlg()!);
    await settle();
    expect(puts).toHaveLength(0);
  });

  it('keeps the dialog and the text when the server refuses, and saves on retry', async () => {
    const { puts, state } = await mount();
    fireEvent.click(openBtn()!);
    flush();
    type(textBox(), TEXT);
    state.fail = { status: 403, error: 'forbidden', message: 'Uploads are not allowed here.' };
    await submit();
    expect(dlg()).not.toBeNull();
    expect(textBox().value).toBe(TEXT);
    expect(screen.getAllByText('Uploads are not allowed here.').length).toBeGreaterThan(0);
    expect(mode()).toBe('browse');
    // Any edit clears the server's message; then the same text can be sent again.
    type(textBox(), TEXT + ' ');
    type(textBox(), TEXT);
    await submit();
    expect(puts).toHaveLength(2);
    expect(puts[1].body).toBe(TEXT);
    expect(dlg()).toBeNull();
    expect(mode()).toBe('view');
  });

  it('refuses text over the upload limit before sending, and a 413 shows the same message', async () => {
    const { puts, state } = await mount({ info: { maxUpload: 4 } });
    fireEvent.click(openBtn()!);
    flush();
    type(textBox(), 'hello');
    expect(screen.getByText('Too large. The upload limit is 4 B.')).toBeTruthy();
    expect(save().disabled).toBe(true);
    expect(puts).toHaveLength(0);
    // A multi-byte character counts by its UTF-8 size.
    type(textBox(), 'éé');
    expect(save().disabled).toBe(false);
    state.fail = { status: 413, error: 'too_large', message: 'raw server text' };
    await submit();
    expect(puts).toHaveLength(1);
    expect(dlg()).not.toBeNull();
    expect(screen.getAllByText('Too large. The upload limit is 4 B.').length).toBeGreaterThan(0);
    expect(screen.queryByText('raw server text')).toBeNull();
  });

  it('can not be cancelled while saving, and a late finish opens the file without touching other dialogs', async () => {
    let release!: () => void;
    const { puts, state } = await mount();
    state.gate = new Promise<void>((r) => (release = r));
    fireEvent.click(openBtn()!);
    flush();
    type(textBox(), 'slow');
    fireEvent.click(save());
    await settle();
    expect(puts).toHaveLength(1);
    expect((screen.getByRole('button', { name: 'Cancel' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.keyDown(textBox(), { key: 'Escape' });
    flush();
    expect(dlg()).not.toBeNull();
    release();
    await settle();
    expect(dlg()).toBeNull();
    expect(mode()).toBe('view');
  });

  it('only opens the file in the viewer while its dialog is still the open one', async () => {
    const h = { dir: () => '/d/', refresh: async () => {}, select: () => {} } as unknown as BrowserHandle;
    await mount();
    const url = () => path();
    const before = url();
    await savePaste(h, '/d/', 'quiet.txt', 'x', () => false);
    expect(url()).toBe(before);
    expect(mode()).not.toBe('view');
    await savePaste(h, '/d/', 'loud.txt', 'x');
    expect(mode()).toBe('view');
  });

  it('on touch, the Upload menu lists New paste last and opens the dialog', async () => {
    touch();
    const { container } = await mount();
    fireEvent.click(container.querySelector<HTMLButtonElement>('.pop button.btn.pri')!);
    flush();
    const items = [...screen.getByRole('menu', { name: 'Upload' }).querySelectorAll('[role=menuitem]')];
    expect(items.map((i) => i.textContent)).toEqual(['Choose files', 'Take photo', 'Record video', 'New paste']);
    fireEvent.click(items[3]);
    flush();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(dlg()).not.toBeNull();
  });
});
