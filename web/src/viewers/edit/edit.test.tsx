import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from 'vitest';
import { info } from '../../api/info';
import type { Entry, Op } from '../../api/types';
import { setPrefixForTest } from '../../app/prefix';
import { navigate, viewUrl } from '../../app/router';
import { theme } from '../../app/theme';
import { entryActions, entryContext } from '../../browser/entry';
import { registerBrowserActions } from '../../browser/entry-actions';
import { entry, go, INFO, listing, resetAll, settle, stubServer as stubListing } from '../../browser/testutil';
import { ViewerFrame } from '../../viewer';
import { dropEditRequest, requestEdit } from './mode';
import { dismissToast, ToastHost, toastItems } from '../../lib/toast';
import Editor from './index';
import { PLAIN_LINES } from '../code/lines';
import { lineStart } from './text';

// A toy tokenizer: wraps every line in <b> (<u> for the dark theme), and records the theme of each load.
const tok = vi.hoisted(() => ({
  themes: [] as string[],
  gate: null as null | Promise<void>,
  /** One per load, taken in order: that load waits for it. */
  gates: [] as Promise<void>[],
  /** Loads fail. */
  reject: false,
  /** The tokenizer throws when it is used. */
  throws: false,
}));
vi.mock('../../lib/highlight', async (orig) => {
  const real = await orig<typeof import('../../lib/highlight')>();
  return {
    ...real,
    lineTokenizer: async (_lang: string | null, t: string) => {
      tok.themes.push(t);
      const mine = tok.gates.shift();
      await tok.gate;
      await mine;
      if (tok.reject) throw new Error('grammar failed to load');
      const tag = t === 'dark' ? 'u' : 'b';
      return {
        tokenize: (code: string) => {
          if (tok.throws) throw new Error('grammar blew up');
          return { lines: code.split('\n').map((l) => `<${tag}>${real.escapeHtml(l)}</${tag}>`), state: undefined };
        },
        same: () => true,
      };
    },
  };
});

type Init = RequestInit & { headers?: Record<string, string> };

interface Server {
  /** Bytes the next GET returns. */
  body: Uint8Array;
  etag: string | null;
  /** What the next PUT answers: a status, or 200 with the new ETag. */
  put: { status: number; etag: string; message?: string };
  gets: number;
  puts: { url: string; headers: Record<string, string>; body: string }[];
}

const bytes = (s: string) => new TextEncoder().encode(s);
const file: Entry = entry('/docs/', 'a.txt', 'text', { size: 5, mtime: 1 });

let srv: Server;

function stubServer() {
  srv = { body: bytes('hello'), etag: '"v1"', put: { status: 200, etag: '"v2"' }, gets: 0, puts: [] };
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init: Init = {}) => {
      if (init.method === 'PUT') {
        srv.puts.push({ url, headers: init.headers ?? {}, body: String(init.body) });
        if (srv.put.status !== 200) {
          return new Response(JSON.stringify({ error: 'conflict', message: srv.put.message ?? 'nope' }), {
            status: srv.put.status,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        const e: Entry = { ...file, size: String(init.body).length, mtime: 2 };
        return new Response(JSON.stringify(e), { status: 200, headers: { ETag: srv.put.etag, 'Content-Type': 'application/json' } });
      }
      srv.gets++;
      const h: Record<string, string> = srv.etag ? { ETag: srv.etag } : {};
      return new Response(srv.body.slice(), { headers: h });
    }),
  );
}

interface Spies {
  onSaved: Mock<(entry: Entry, text: string) => void>;
  onExit: Mock<() => void>;
  onDirty: Mock<(dirty: boolean) => void>;
}

async function mount(
  over: { maxBytes?: number; wrap?: boolean; line?: number; lang?: string | null; seed?: { text: string; lines: string[] } | null } = {},
): Promise<Spies> {
  const spies: Spies = { onSaved: vi.fn<Spies['onSaved']>(), onExit: vi.fn<Spies['onExit']>(), onDirty: vi.fn<Spies['onDirty']>() };
  render(() => (
    <>
      <Editor entry={file} dir="/docs/" maxBytes={over.maxBytes ?? 1024} wrap={over.wrap ?? false} line={over.line} lang={over.lang} seed={over.seed} {...spies} />
      <ToastHost />
    </>
  ));
  await settle();
  return spies;
}

const field = () => screen.getByLabelText('Edit a.txt') as HTMLTextAreaElement;
const btn = (name: string) => screen.getByRole('button', { name }) as HTMLButtonElement;
const type = async (v: string) => {
  fireEvent.input(field(), { target: { value: v } });
  await settle();
};

beforeEach(() => {
  setPrefixForTest('');
  stubServer();
});
afterEach(() => {
  vi.unstubAllGlobals();
  for (const t of toastItems()) dismissToast(t.id);
  document.body.innerHTML = '';
});

describe('Editor: loading', () => {
  it('loads the file fresh and shows it in a labelled field', async () => {
    await mount();
    expect(field().value).toBe('hello');
    expect((fetch as ReturnType<typeof vi.fn>).mock.calls[0][1].cache).toBe('reload');
    expect(btn('Save').disabled).toBe(true);
  });

  it('wraps for markdown and text, not for code', async () => {
    await mount({ wrap: true });
    expect(field().getAttribute('wrap')).toBe('soft');
  });

  it('turns wrapping off for code', async () => {
    await mount({ wrap: false });
    expect(field().getAttribute('wrap')).toBe('off');
  });
});

describe('Editor: read-only reasons', () => {
  const expectReadOnly = (re: RegExp) => {
    expect(screen.queryByLabelText('Edit a.txt')).toBeNull();
    const note = document.querySelector('[data-readonly]');
    expect(note?.getAttribute('role') ?? note?.closest('[role=status]')?.getAttribute('role')).toBe('status');
    expect(note?.textContent).toMatch(re);
    expect(screen.queryByRole('button', { name: 'Save' })).toBeNull();
  };

  it('a file over the cap', async () => {
    srv.body = bytes('x'.repeat(2000));
    await mount({ maxBytes: 1024 });
    expectReadOnly(/over 1\.0 KB.*read-only/);
  });

  it('invalid UTF-8', async () => {
    srv.body = new Uint8Array([0x68, 0xff, 0xfe]);
    await mount();
    expectReadOnly(/isn't valid UTF-8/);
  });

  it('a NUL byte', async () => {
    srv.body = new Uint8Array([0x68, 0x00, 0x69]);
    await mount();
    expectReadOnly(/binary data/);
  });

  it('no ETag', async () => {
    srv.etag = null;
    await mount();
    expectReadOnly(/no ETag/);
  });

  it('Back leaves edit mode', async () => {
    srv.etag = null;
    const s = await mount();
    fireEvent.click(btn('Back'));
    expect(s.onExit).toHaveBeenCalledOnce();
  });
});

describe('Editor: dirty flag and saving', () => {
  it('reports dirty on a change and clean when it is undone', async () => {
    const s = await mount();
    await type('hello!');
    expect(s.onDirty).toHaveBeenLastCalledWith(true);
    expect(btn('Save').disabled).toBe(false);
    await type('hello');
    expect(s.onDirty).toHaveBeenLastCalledWith(false);
    expect(btn('Save').disabled).toBe(true);
  });

  it('saves with If-Match, overwrite and the new text, then goes clean and keeps the new ETag', async () => {
    const s = await mount();
    await type('hello world');
    fireEvent.click(btn('Save'));
    await settle();
    const put = srv.puts[0];
    expect(put.url).toBe('/__serv/api/fs/edit?path=/docs/&name=a.txt&onConflict=overwrite');
    expect(put.headers['If-Match']).toBe('"v1"');
    expect(put.body).toBe('hello world');
    expect(s.onSaved).toHaveBeenCalledOnce();
    expect(s.onSaved.mock.calls[0][1]).toBe('hello world');
    expect(s.onDirty).toHaveBeenLastCalledWith(false);
    expect(btn('Save').disabled).toBe(true);
    expect(screen.getByText('Saved')).toBeTruthy();
    // It stays in edit mode, and the next save carries the ETag from the last one.
    expect(s.onExit).not.toHaveBeenCalled();
    await type('hello world 2');
    fireEvent.click(btn('Save'));
    await settle();
    expect(srv.puts[1].headers['If-Match']).toBe('"v2"');
  });

  it('refetches the raw URL after a save', async () => {
    await mount();
    const before = srv.gets;
    await type('x');
    fireEvent.click(btn('Save'));
    await settle();
    expect(srv.gets).toBe(before + 1);
  });

  it('saves on Ctrl+S', async () => {
    await mount();
    await type('changed');
    fireEvent.keyDown(field(), { key: 's', ctrlKey: true });
    await settle();
    expect(srv.puts).toHaveLength(1);
  });

  it('saves on Ctrl+S after Esc blurred the field, and keeps the browser from saving the page', async () => {
    await mount();
    await type('changed');
    field().focus();
    fireEvent.keyDown(field(), { key: 'Escape' });
    expect(document.activeElement).not.toBe(field());
    const ev = new KeyboardEvent('keydown', { key: 's', ctrlKey: true, bubbles: true, cancelable: true });
    document.body.dispatchEvent(ev);
    await settle();
    expect(ev.defaultPrevented).toBe(true);
    expect(srv.puts).toHaveLength(1);
  });

  it('does nothing on Ctrl+S when clean', async () => {
    await mount();
    fireEvent.keyDown(field(), { key: 's', ctrlKey: true });
    await settle();
    expect(srv.puts).toHaveLength(0);
  });

  it('shows another error inline and as a toast, and keeps the text', async () => {
    srv.put = { status: 409, etag: '', message: 'a folder has that name' };
    await mount();
    await type('mine');
    fireEvent.click(btn('Save'));
    await settle();
    expect(screen.getAllByText('a folder has that name').length).toBeGreaterThan(0);
    expect(document.querySelector('[data-failure]')).toBeTruthy();
    expect(field().value).toBe('mine');
    expect(btn('Save').disabled).toBe(false);
  });

  it('disables Save and says why when the text is over the cap', async () => {
    await mount({ maxBytes: 1024 });
    await type('x'.repeat(1025));
    expect(btn('Save').disabled).toBe(true);
    expect(document.querySelector('[data-toolarge]')?.textContent).toMatch(/over the 1\.0 KB limit/);
    fireEvent.keyDown(field(), { key: 's', ctrlKey: true });
    await settle();
    expect(srv.puts).toHaveLength(0);
  });

  it('counts bytes, not characters, against the cap', async () => {
    await mount({ maxBytes: 1024 });
    await type('é'.repeat(600));
    expect(btn('Save').disabled).toBe(true);
  });
});

describe('Editor: a 412', () => {
  const conflict = async () => {
    const s = await mount();
    await type('mine');
    srv.put = { status: 412, etag: '' };
    fireEvent.click(btn('Save'));
    await settle();
    return s;
  };

  it('shows the bar with all three choices and keeps the text', async () => {
    await conflict();
    const bar = screen.getByRole('alert');
    expect(bar.textContent).toMatch(/changed elsewhere/);
    for (const n of ['Reload', 'Overwrite', 'Keep editing']) expect(btn(n)).toBeTruthy();
    expect(field().value).toBe('mine');
  });

  it('Keep editing closes the bar and leaves the text dirty', async () => {
    const s = await conflict();
    fireEvent.click(btn('Keep editing'));
    await settle();
    expect(document.querySelector('[data-conflict]')).toBeNull();
    expect(field().value).toBe('mine');
    expect(s.onDirty).toHaveBeenLastCalledWith(true);
  });

  it('Reload drops my changes and loads the current file with its ETag', async () => {
    const s = await conflict();
    srv.body = bytes('theirs');
    srv.etag = '"v9"';
    fireEvent.click(btn('Reload'));
    await settle();
    expect(field().value).toBe('theirs');
    expect(document.querySelector('[data-conflict]')).toBeNull();
    expect(s.onDirty).toHaveBeenLastCalledWith(false);
    // A save after the reload is checked against the reloaded ETag.
    srv.put = { status: 200, etag: '"v10"' };
    await type('theirs!');
    fireEvent.click(btn('Save'));
    await settle();
    expect(srv.puts.at(-1)?.headers['If-Match']).toBe('"v9"');
  });

  it('Overwrite saves again without If-Match', async () => {
    const s = await conflict();
    srv.put = { status: 200, etag: '"v5"' };
    fireEvent.click(btn('Overwrite'));
    await settle();
    const put = srv.puts.at(-1)!;
    expect(put.headers['If-Match']).toBeUndefined();
    expect(put.body).toBe('mine');
    expect(put.url).toContain('onConflict=overwrite');
    expect(document.querySelector('[data-conflict]')).toBeNull();
    expect(s.onSaved).toHaveBeenCalledOnce();
    expect(s.onDirty).toHaveBeenLastCalledWith(false);
  });
});

describe('Editor: line endings and BOM', () => {
  it('saves an all-CRLF file as CRLF', async () => {
    srv.body = bytes('a\r\nb\r\n');
    await mount();
    expect(field().value).toBe('a\nb\n');
    await type('a\nb\nc\n');
    fireEvent.click(btn('Save'));
    await settle();
    expect(srv.puts[0].body).toBe('a\r\nb\r\nc\r\n');
  });

  it('puts a BOM back', async () => {
    srv.body = new Uint8Array([0xef, 0xbb, 0xbf, ...bytes('hi')]);
    await mount();
    expect(field().value).toBe('hi');
    await type('hi!');
    fireEvent.click(btn('Save'));
    await settle();
    expect(srv.puts[0].body).toBe('﻿hi!');
  });

  it('warns about mixed endings, saves LF, and then drops the warning', async () => {
    srv.body = bytes('a\r\nb\nc');
    await mount();
    expect(document.querySelector('[data-mixed]')?.textContent).toMatch(/mixes line endings/);
    await type('a\nb\nc!');
    fireEvent.click(btn('Save'));
    await settle();
    expect(srv.puts[0].body).toBe('a\nb\nc!');
    expect(document.querySelector('[data-mixed]')).toBeNull();
  });

  it('has no warning for a plain LF file', async () => {
    await mount();
    expect(document.querySelector('[data-mixed]')).toBeNull();
  });
});

describe('Editor: leaving', () => {
  it('Done exits at once when clean', async () => {
    const s = await mount();
    fireEvent.click(btn('Done'));
    expect(s.onExit).toHaveBeenCalledOnce();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('Done with changes asks first; Keep editing stays', async () => {
    const s = await mount();
    await type('changed');
    fireEvent.click(btn('Done'));
    await settle();
    expect(screen.getByRole('dialog', { name: 'Discard changes?' })).toBeTruthy();
    fireEvent.click(btn('Keep editing'));
    await settle();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(s.onExit).not.toHaveBeenCalled();
    expect(field().value).toBe('changed');
  });

  it('Discard exits', async () => {
    const s = await mount();
    await type('changed');
    fireEvent.click(btn('Done'));
    await settle();
    fireEvent.click(btn('Discard'));
    expect(s.onExit).toHaveBeenCalledOnce();
  });

  it('blocks beforeunload while dirty and not when clean', async () => {
    await mount();
    const clean = new Event('beforeunload', { cancelable: true });
    window.dispatchEvent(clean);
    expect(clean.defaultPrevented).toBe(false);
    await type('changed');
    const dirty = new Event('beforeunload', { cancelable: true });
    window.dispatchEvent(dirty);
    expect(dirty.defaultPrevented).toBe(true);
  });
});

describe('Editor: keys', () => {
  it('Tab inserts a tab character at the caret', async () => {
    await mount();
    field().setSelectionRange(2, 2);
    const ev = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true });
    field().dispatchEvent(ev);
    await settle();
    expect(ev.defaultPrevented).toBe(true);
    expect(field().value).toBe('he\tllo');
  });

  it('Shift+Tab is left to move focus', async () => {
    await mount();
    const ev = new KeyboardEvent('keydown', { key: 'Tab', shiftKey: true, bubbles: true, cancelable: true });
    field().dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(false);
  });

  it('Esc blurs the field', async () => {
    await mount();
    await settle();
    field().focus();
    expect(document.activeElement).toBe(field());
    fireEvent.keyDown(field(), { key: 'Escape' });
    expect(document.activeElement).not.toBe(field());
  });
});

describe('Editor: caret and scroll', () => {
  const text = 'one\ntwo\nthree\nfour\nfive\n';
  let focus: ReturnType<typeof vi.spyOn>;
  let top: number;
  const markerTop = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetTop');

  beforeEach(() => {
    srv.body = bytes(text);
    top = 120;
    focus = vi.spyOn(HTMLTextAreaElement.prototype, 'focus');
    // jsdom has no layout: the mirror's marker sits `top` px down whenever it is measured.
    Object.defineProperty(HTMLElement.prototype, 'offsetTop', { configurable: true, get: () => top });
  });
  afterEach(() => {
    focus.mockRestore();
    if (markerTop) Object.defineProperty(HTMLElement.prototype, 'offsetTop', markerTop);
    else delete (HTMLElement.prototype as { offsetTop?: number }).offsetTop;
  });

  it('opens at the start with the field focused, not at the end', async () => {
    await mount();
    expect(field().selectionStart).toBe(0);
    expect(field().selectionEnd).toBe(0);
    expect(field().scrollTop).toBe(0);
    expect(document.activeElement).toBe(field());
    expect(focus).toHaveBeenCalledWith({ preventScroll: true });
  });

  it('puts the caret at the start of `line` and scrolls it to the top', async () => {
    await mount({ line: 3 });
    expect(field().selectionStart).toBe(lineStart(text, 3));
    expect(field().selectionEnd).toBe(lineStart(text, 3));
    expect(field().scrollTop).toBe(120);
    expect(field().scrollLeft).toBe(0);
    expect(focus).toHaveBeenCalledWith({ preventScroll: true });
  });

  it('removes the measuring mirror from the page', async () => {
    await mount({ line: 3 });
    expect(document.querySelectorAll('[aria-hidden="true"]').length).toBe(0);
  });

  it('clamps a line past the end to the last line', async () => {
    await mount({ line: 500 });
    expect(field().selectionStart).toBe(lineStart(text, 5));
    expect(field().selectionStart).toBeLessThan(text.length);
  });

  it('counts the offset in the LF text for a CRLF file', async () => {
    srv.body = bytes('one\r\ntwo\r\nthree\r\n');
    await mount({ line: 3 });
    expect(field().value).toBe('one\ntwo\nthree\n');
    expect(field().selectionStart).toBe(8);
  });

  it('Reload reopens at the line the caret was on', async () => {
    await mount();
    await type('a\nb\nc\nd');
    field().setSelectionRange(4, 4);
    srv.put = { status: 412, etag: '' };
    fireEvent.click(btn('Save'));
    await settle();
    srv.body = bytes('w\nx\ny\nz\nq\n');
    srv.etag = '"v9"';
    fireEvent.click(btn('Reload'));
    await settle();
    expect(field().value).toBe('w\nx\ny\nz\nq\n');
    expect(field().selectionStart).toBe(lineStart(field().value, 3));
  });
});

describe('Editor: highlighted layer', () => {
  const rowsOf = () => Array.from(document.querySelectorAll('.hl .cl pre')) as HTMLElement[];
  const pane = () => document.querySelector('.edt .pane') as HTMLElement;

  beforeEach(() => {
    tok.themes = [];
    tok.gate = null;
    tok.gates = [];
    tok.reject = false;
    tok.throws = false;
    theme().setMode('light');
  });

  it('draws one row per line, including the empty last one, under the unchanged field', async () => {
    srv.body = bytes('a\nb\n');
    await mount({ lang: 'rust', wrap: false });
    expect(pane().classList.contains('over')).toBe(true);
    expect(rowsOf()).toHaveLength(3);
    expect(rowsOf()[0].innerHTML).toBe('<b>a</b>');
    expect(document.querySelector('.hl')?.getAttribute('aria-hidden')).toBe('true');
    expect(field().value).toBe('a\nb\n');
    expect(field().getAttribute('wrap')).toBe('off');
  });

  it('has no layer without a language', async () => {
    await mount({ lang: null });
    expect(document.querySelector('.hl')).toBeNull();
    expect(pane().classList.contains('over')).toBe(false);
    await mount({});
    expect(document.querySelector('.hl')).toBeNull();
  });

  it('typing changes the matching row', async () => {
    srv.body = bytes('a\nb');
    await mount({ lang: 'rust' });
    await type('a\nxyz');
    expect(rowsOf().map((r) => r.textContent)).toEqual(['a', 'xyz']);
    expect(rowsOf()[1].innerHTML).toBe('<b>xyz</b>');
  });

  it('a scroll of the field moves the rows', async () => {
    srv.body = bytes('a\nb');
    await mount({ lang: 'rust' });
    const f = field();
    f.scrollTop = 40;
    f.scrollLeft = 7;
    fireEvent.scroll(f);
    expect((document.querySelector('.hl .rows') as HTMLElement).style.transform).toBe('translate(-7px, -40px)');
  });

  it('widens the gutter when the line count gains a digit', async () => {
    srv.body = bytes('x\n'.repeat(8) + 'x');
    await mount({ lang: 'rust' });
    const gw = () => pane().style.getPropertyValue('--gw');
    expect(gw()).toContain('1ch');
    await type('x\n'.repeat(9) + 'x');
    expect(gw()).toContain('2ch');
  });

  it("shows the viewer's lines until the tokenizer resolves, and ignores a seed for other text", async () => {
    let open!: () => void;
    tok.gate = new Promise<void>((r) => (open = r));
    srv.body = bytes('a\nb\n');
    await mount({ lang: 'rust', seed: { text: 'a\r\nb\r\n', lines: ['<i>a</i>', '<i>b</i>'] } });
    expect(rowsOf().map((r) => r.innerHTML)).toEqual(['<i>a</i>', '<i>b</i>', '']);
    open();
    await settle();
    expect(rowsOf()[0].innerHTML).toBe('<b>a</b>');
  });

  it('ignores a seed for different text', async () => {
    tok.gate = new Promise<void>(() => {});
    srv.body = bytes('a\nb');
    await mount({ lang: 'rust', seed: { text: 'other', lines: ['<i>other</i>'] } });
    expect(rowsOf().map((r) => r.innerHTML)).toEqual(['a', 'b']);
  });

  it('loads a tokenizer for the new theme', async () => {
    await mount({ lang: 'rust' });
    expect(tok.themes.at(-1)).toBe('light');
    theme().setMode('dark');
    await settle();
    expect(tok.themes.at(-1)).toBe('dark');
  });

  it('drops the layer past the line limit and brings it back', async () => {
    await mount({ lang: 'rust' });
    // PLAIN_LINES lines ending in a newline are PLAIN_LINES lines to the viewer, so still highlighted.
    await type('\n'.repeat(PLAIN_LINES));
    expect(document.querySelector('.hl')).not.toBeNull();
    await type('\n'.repeat(PLAIN_LINES + 1));
    expect(document.querySelector('.hl')).toBeNull();
    expect(pane().classList.contains('over')).toBe(false);
    await type('a\nb');
    expect(rowsOf().map((r) => r.textContent)).toEqual(['a', 'b']);
  });

  it('Reload redraws the rows from the new text and reopens at the caret line', async () => {
    await mount({ lang: 'rust' });
    await type('a\nb\nc\nd');
    field().setSelectionRange(4, 4);
    srv.put = { status: 412, etag: '' };
    fireEvent.click(btn('Save'));
    await settle();
    srv.body = bytes('w\nx\ny\nz\nq\n');
    srv.etag = '"v9"';
    fireEvent.click(btn('Reload'));
    await settle();
    expect(rowsOf().map((r) => r.textContent)).toEqual(['w', 'x', 'y', 'z', 'q', '']);
    expect(field().selectionStart).toBe(lineStart(field().value, 3));
  });

  it('Tab inserts a tab and mod+S saves with the layer on', async () => {
    await mount({ lang: 'rust' });
    field().setSelectionRange(0, 0);
    fireEvent.keyDown(field(), { key: 'Tab' });
    await settle();
    expect(field().value).toBe('\thello');
    await type('changed');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 's', ctrlKey: true, bubbles: true, cancelable: true }));
    await settle();
    expect(srv.puts).toHaveLength(1);
  });

  it('counts bytes, not characters, against the size limit', async () => {
    // 400,000 euro signs: 400,000 characters but 1.2 MB.
    await mount({ lang: 'rust', maxBytes: 1024 * 1024 });
    expect(document.querySelector('.hl')).not.toBeNull();
    await type('€'.repeat(400_000));
    expect(document.querySelector('.hl')).toBeNull();
    expect(pane().classList.contains('over')).toBe(false);
    await type('€'.repeat(1000));
    expect(rowsOf().map((r) => r.textContent)).toEqual(['€'.repeat(1000)]);
  });

  it('uses the tokenizer of the latest theme when an older load finishes last', async () => {
    let first!: () => void;
    tok.gates = [new Promise<void>((r) => (first = r))];
    srv.body = bytes('a');
    await mount({ lang: 'rust' });
    theme().setMode('dark');
    await settle();
    expect(rowsOf()[0].innerHTML).toBe('<u>a</u>');
    first();
    await settle();
    expect(tok.themes).toEqual(['light', 'dark']);
    expect(rowsOf()[0].innerHTML).toBe('<u>a</u>');
    await type('ab');
    expect(rowsOf()[0].innerHTML).toBe('<u>ab</u>');
  });

  it('keeps the text and plain rows when the grammar fails to load', async () => {
    tok.reject = true;
    srv.body = bytes('a < b\nc');
    await mount({ lang: 'rust' });
    expect(pane().classList.contains('over')).toBe(true);
    expect(rowsOf().map((r) => r.innerHTML)).toEqual(['a &lt; b', 'c']);
    await type('a < b\ncd');
    expect(field().value).toBe('a < b\ncd');
    expect(rowsOf().map((r) => r.innerHTML)).toEqual(['a &lt; b', 'cd']);
  });

  it('keeps editing, as plain rows, when the tokenizer throws', async () => {
    tok.throws = true;
    srv.body = bytes('a\nb');
    await mount({ lang: 'rust' });
    expect(rowsOf().map((r) => r.innerHTML)).toEqual(['a', 'b']);
    await type('a\n<b>');
    expect(field()).toBeTruthy();
    expect(rowsOf().map((r) => r.innerHTML)).toEqual(['a', '&lt;b&gt;']);
    expect(pane().classList.contains('over')).toBe(true);
  });

  it('keeps the tokenizer, and the colours, through a Reload', async () => {
    srv.body = bytes('a\nb');
    await mount({ lang: 'rust' });
    expect(tok.themes).toEqual(['light']);
    await type('a\nb\nc');
    srv.put = { status: 412, etag: '' };
    fireEvent.click(btn('Save'));
    await settle();
    srv.body = bytes('x\ny');
    srv.etag = '"v9"';
    fireEvent.click(btn('Reload'));
    await settle();
    expect(tok.themes).toEqual(['light']);
    expect(rowsOf().map((r) => r.innerHTML)).toEqual(['<b>x</b>', '<b>y</b>']);
  });

  describe('the resize observer', () => {
    const made: { disconnected: boolean }[] = [];
    beforeEach(() => {
      made.length = 0;
      vi.stubGlobal(
        'ResizeObserver',
        class {
          rec = { disconnected: false };
          constructor() {
            made.push(this.rec);
          }
          observe() {}
          unobserve() {}
          disconnect() {
            this.rec.disconnected = true;
          }
        },
      );
    });
    afterEach(() => vi.unstubAllGlobals());

    it('is replaced, not stacked, by a Reload, and is gone when the editor closes', async () => {
      // The fetch stub was removed by unstubAllGlobals of a previous test: set it up again.
      stubServer();
      const { unmount } = render(() => (
        <Editor entry={file} dir="/docs/" maxBytes={1024} wrap={false} lang="rust" onSaved={() => {}} onExit={() => {}} onDirty={() => {}} />
      ));
      await settle();
      expect(made).toHaveLength(1);
      await type('changed');
      srv.put = { status: 412, etag: '' };
      fireEvent.click(btn('Save'));
      await settle();
      fireEvent.click(btn('Reload'));
      await settle();
      expect(made).toHaveLength(2);
      expect(made.map((m) => m.disconnected)).toEqual([true, false]);
      unmount();
      expect(made.every((m) => m.disconnected)).toBe(true);
    });
  });
});

describe('an edit asked for before the viewer opens', () => {
  const T = '/e/';
  const entries = () => [
    entry(T, 'c.txt', 'text', { size: 5 }),
    entry(T, 'd.txt', 'text', { size: 5 }),
    entry(T, 'z.txt', 'text', { size: 5, isSymlink: true }),
    entry(T, 'm.md', 'markdown', { size: 5 }),
  ];

  function serve(can: Op[] = ['read', 'edit']) {
    resetAll();
    const base = stubListing({ info: INFO, lists: { [T]: listing(T, entries(), can) } });
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const u = new URL(String(input), 'http://x');
        if (!u.pathname.startsWith('/__serv/')) return new Response('hello', { headers: { ETag: '"v1"' } });
        return base(input, init);
      }),
    );
  }

  async function show(name: string) {
    go(`${T}${name}?view`);
    const r = render(() => <ViewerFrame />);
    await settle();
    return r;
  }
  const editor = (name: string) => screen.queryByLabelText(`Edit ${name}`);
  const opened = (name: string) => vi.waitFor(() => expect(editor(name)).not.toBeNull(), { timeout: 5000 });
  const viewing = (c: HTMLElement) =>
    vi.waitFor(() => expect(c.querySelector('[data-viewer="code"]')).not.toBeNull(), { timeout: 5000 });

  afterEach(() => dropEditRequest());

  it('opens the editor once edit is available, and only once', async () => {
    serve();
    requestEdit('/e/c.txt');
    const first = await show('c.txt');
    await opened('c.txt');
    first.unmount();
    const again = await show('c.txt');
    await viewing(again.container);
    await settle();
    expect(editor('c.txt')).toBeNull();
  });

  it.each([
    ['open', false],
    ['being edited', true],
  ])('opens the editor on a step from a file of the same kind that is %s', async (_name, editing) => {
    serve();
    const r = await show('c.txt');
    await viewing(r.container);
    await settle();
    if (editing) {
      requestEdit('/e/c.txt');
      await opened('c.txt');
    }
    requestEdit('/e/d.txt');
    navigate(viewUrl('/e/d.txt'));
    await opened('d.txt');
    await settle();
    expect(editor('d.txt')).not.toBeNull();
    expect(editor('c.txt')).toBeNull();
    // Stepping back doesn't bring the old editor with it.
    navigate(viewUrl('/e/c.txt'));
    await viewing(r.container);
    await settle();
    expect(editor('c.txt')).toBeNull();
    expect(editor('d.txt')).toBeNull();
  });

  it('is forgotten when unsaved changes refuse the step', async () => {
    serve();
    requestEdit('/e/c.txt');
    const r = await show('c.txt');
    await opened('c.txt');
    fireEvent.input(editor('c.txt')!, { target: { value: 'changed' } });
    await settle();
    await info();
    const off = registerBrowserActions();
    flush();
    const target = entries().find((e) => e.name === 'm.md')!;
    const ctx = entryContext({ dir: T, can: ['read', 'edit'] }, target, 'search');
    entryActions(ctx)
      .find((a) => a.id === 'edit')!
      .run(ctx);
    off();
    await settle();
    expect(editor('c.txt')).not.toBeNull();
    fireEvent.click(document.querySelector('[data-action="done"]')!);
    await settle();
    fireEvent.click(document.querySelector('[data-action="discard"]')!);
    await settle();
    // Opened later, only to be read.
    navigate(viewUrl('/e/m.md'));
    await vi.waitFor(() => expect(r.container.querySelector('[data-viewer="markdown"]')).not.toBeNull(), { timeout: 5000 });
    await settle();
    expect(editor('m.md')).toBeNull();
  });

  it('is dropped by the viewer of another file', async () => {
    serve();
    requestEdit('/e/c.txt');
    const other = await show('d.txt');
    await viewing(other.container);
    await settle();
    expect(editor('d.txt')).toBeNull();
    other.unmount();
    const r = await show('c.txt');
    await viewing(r.container);
    await settle();
    expect(editor('c.txt')).toBeNull();
  });

  it.each([
    ['a symlink', 'z.txt', ['read', 'edit']],
    ['a folder without edit', 'c.txt', ['read']],
  ] as [string, string, Op[]][])('waits on %s, and closing forgets it', async (_name, name, can) => {
    serve(can);
    requestEdit(T + name);
    const r = await show(name);
    await viewing(r.container);
    await settle();
    expect(editor(name)).toBeNull();
    r.unmount();
    serve();
    const later = await show(name === 'z.txt' ? 'c.txt' : name);
    await viewing(later.container);
    await settle();
    expect(screen.queryByLabelText(/^Edit (c|z)\.txt$/, { selector: 'textarea' })).toBeNull();
  });
});
