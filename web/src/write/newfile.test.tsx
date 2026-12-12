import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry, Info, Op } from '../api/types';
import { mode, path } from '../app/router';
import { Browser } from '../browser';
import { entry, fakeLayout, go, INFO, listing, press, resetAll, settle, stubServer } from '../browser/testutil';
import { ToastHost } from '../lib/toast';
import { WriteLayer } from '.';

const D = '/d/';
const ALL: Op[] = ['read', 'upload', 'mkdir', 'edit'];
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

const readBlob = (b: Blob | string) =>
  typeof b === 'string'
    ? Promise.resolve(b)
    : new Promise<string>((ok, bad) => {
        const r = new FileReader();
        r.onload = () => ok(String(r.result));
        r.onerror = () => bad(r.error);
        r.readAsText(b);
      });

/** A fake server for one folder. A `PUT` to the edit route records the request and adds the file; a taken name is a 409. */
async function mount(opts: { can?: Op[]; info?: Partial<Info>; entries?: Entry[] } = {}) {
  const entries: Entry[] = opts.entries ?? [entry(D, 'a.txt', 'text', { size: 10 }), entry(D, 'notes.txt', 'text', { size: 5 })];
  const info = { ...INFO, writable: true, ...opts.info };
  const lists: Parameters<typeof stubServer>[0]['lists'] = {};
  const sync = () => (lists[D] = listing(D, entries, opts.can ?? ALL));
  sync();
  const base = stubServer({ info, lists, files: { '/d/a.txt': 'a' } });
  const puts: Put[] = [];
  const json = (b: unknown, status = 200) =>
    new Response(JSON.stringify(b), { status, headers: { 'Content-Type': 'application/json' } });
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = new URL(String(input), 'http://x');
      if (u.pathname === '/__serv/api/fs/edit') {
        const body = await readBlob(init!.body as Blob | string);
        puts.push({
          url: String(input),
          method: init?.method ?? 'GET',
          headers: { ...(init?.headers as Record<string, string>) },
          body,
        });
        const name = u.searchParams.get('name')!;
        if (entries.some((e) => e.name === name))
          return json({ error: 'conflict', message: `“${name}” already exists.` }, 409);
        const e = entry(D, name, 'text', { size: body.length });
        entries.push(e);
        sync();
        return json(e);
      }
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
  return { ...r, puts };
}

const openBtn = () => screen.queryByRole('button', { name: 'New file' });
const dlg = () => screen.queryByRole('dialog', { name: 'New file' });
const textBox = () => screen.getByRole('textbox', { name: 'Text' }) as HTMLTextAreaElement;
const nameBox = () => screen.getByRole('textbox', { name: 'File name' }) as HTMLInputElement;
const type = (el: HTMLInputElement | HTMLTextAreaElement, v: string) => {
  el.value = v;
  fireEvent.input(el);
  flush();
};
const create = () => screen.getByRole('button', { name: 'Create file' }) as HTMLButtonElement;
const submit = async () => {
  fireEvent.click(create());
  await settle();
};

describe('New file', () => {
  it('is offered with edit only, in the header between New folder and New paste', async () => {
    const a = await mount();
    const btns = [...document.querySelectorAll('.wbtns .btn')].map((b) => b.textContent);
    expect(btns.indexOf('New file')).toBe(btns.indexOf('New folder') + 1);
    expect(btns.indexOf('New paste')).toBe(btns.indexOf('New file') + 1);
    expect(openBtn()).toHaveAttribute('title', 'New file (Shift+F)');
    a.unmount();
    resetAll();
    const b = await mount({ can: ['read', 'upload', 'mkdir'] });
    expect(openBtn()).toBeNull();
    b.unmount();
    resetAll();
    await mount({ info: { writable: false } });
    expect(openBtn()).toBeNull();
  });

  it('an edit-only folder shows New file, still visible on a phone, and no Upload', async () => {
    await mount({ can: ['read', 'edit'] });
    expect(openBtn()).not.toBeNull();
    expect(openBtn()).not.toHaveClass('hide-sm');
    expect(screen.queryByRole('button', { name: 'Upload files' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'New paste' })).toBeNull();
  });

  it('Shift+F opens it only with edit, and not in the viewer', async () => {
    const a = await mount({ can: ['read', 'upload', 'mkdir'] });
    press('F', { shiftKey: true });
    expect(dlg()).toBeNull();
    a.unmount();
    resetAll();
    await mount();
    go('/d/a.txt?view');
    await settle();
    expect(mode()).toBe('view');
    press('F', { shiftKey: true });
    expect(dlg()).toBeNull();
    go(D);
    await settle();
    press('F', { shiftKey: true });
    expect(dlg()).not.toBeNull();
  });

  it('creates the file with onConflict=fail and opens the viewer', async () => {
    const { puts } = await mount();
    fireEvent.click(openBtn()!);
    flush();
    expect(create().disabled).toBe(true);
    type(nameBox(), 'todo.md');
    type(textBox(), '# héllo\n');
    expect(create().disabled).toBe(false);
    await submit();
    expect(puts).toHaveLength(1);
    expect(puts[0].method).toBe('PUT');
    expect(puts[0].url).toBe('/__serv/api/fs/edit?path=/d/&name=todo.md&onConflict=fail');
    expect(puts[0].headers['X-Serv-Write']).toBe('1');
    expect(puts[0].body).toBe('# héllo\n');
    expect(dlg()).toBeNull();
    expect(mode()).toBe('view');
    expect(path()).toBe('/d/todo.md');
  });

  it('allows an empty file', async () => {
    const { puts } = await mount();
    fireEvent.click(openBtn()!);
    flush();
    type(nameBox(), 'empty.txt');
    await submit();
    expect(puts).toHaveLength(1);
    expect(puts[0].body).toBe('');
    expect(path()).toBe('/d/empty.txt');
  });

  it('needs a name, and refuses a taken or invalid one', async () => {
    const { puts } = await mount();
    fireEvent.click(openBtn()!);
    flush();
    type(textBox(), 'x');
    expect(create().disabled).toBe(true);
    type(nameBox(), 'notes.txt');
    expect(create().disabled).toBe(true);
    expect(screen.getByRole('dialog').textContent).toContain('“notes.txt” already exists');
    type(nameBox(), 'a/b');
    expect(create().disabled).toBe(true);
    expect(puts).toHaveLength(0);
  });

  it('refuses text over the edit limit', async () => {
    const { puts } = await mount({ info: { maxEdit: 10 } });
    fireEvent.click(openBtn()!);
    flush();
    type(nameBox(), 'big.txt');
    type(textBox(), '12345678901');
    expect(create().disabled).toBe(true);
    expect(screen.getByRole('dialog').textContent).toMatch(/Too large/);
    type(textBox(), '1234567890');
    expect(create().disabled).toBe(false);
    expect(puts).toHaveLength(0);
  });

  it('a 409 keeps the dialog open with the message and the text', async () => {
    const entries = [entry(D, 'a.txt', 'text', { size: 10 })];
    const { puts } = await mount({ entries });
    fireEvent.click(openBtn()!);
    flush();
    type(nameBox(), 'late.txt');
    type(textBox(), 'keep me');
    // The name appears on the server after the listing was read.
    entries.push(entry(D, 'late.txt', 'text', { size: 1 }));
    await submit();
    expect(puts).toHaveLength(1);
    expect(dlg()).not.toBeNull();
    expect(textBox().value).toBe('keep me');
    expect(nameBox().value).toBe('late.txt');
    expect(screen.getByRole('dialog').textContent).toContain('already exists');
    expect(mode()).toBe('browse');
  });

  it('on touch, the Upload menu has a New file row that opens the dialog', async () => {
    touch();
    const { container } = await mount();
    fireEvent.click(container.querySelector('.pop .btn.pri') as HTMLElement);
    flush();
    const menu = screen.getByRole('menu', { name: 'Upload' });
    expect([...menu.querySelectorAll('[role=menuitem]')].map((i) => i.textContent)).toContain('New file');
    fireEvent.click(screen.getByRole('menuitem', { name: 'New file' }));
    flush();
    expect(dlg()).not.toBeNull();
    expect(screen.queryByRole('menu', { name: 'Upload' })).toBeNull();
  });

  it('the touch menu has no New file row without edit', async () => {
    touch();
    const { container } = await mount({ can: ['read', 'upload', 'mkdir'] });
    fireEvent.click(container.querySelector('.pop .btn.pri') as HTMLElement);
    flush();
    expect(screen.queryByRole('menuitem', { name: 'New file' })).toBeNull();
  });
});
