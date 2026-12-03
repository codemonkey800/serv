import { fireEvent, render, screen } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry } from '../../api/types';
import { entry } from '../../browser/testutil';
import FontViewer, { DEFAULT_SAMPLE, GLYPHS, RAMP, SAMPLE_KEY } from '.';
import { baseName, fontFormat, readFontInfo } from './info';

// ---- a minimal sfnt with `name` and `maxp` tables ----

function utf16(s: string): number[] {
  return [...s].flatMap((c) => [c.charCodeAt(0) >> 8, c.charCodeAt(0) & 0xff]);
}

function sfnt(family: string, style: string, glyphs: number): ArrayBuffer {
  const recs: [number, number[]][] = [
    [1, utf16(family)],
    [2, utf16(style)],
  ];
  const strings = recs.flatMap(([, b]) => b);
  const name: number[] = [];
  const u16 = (a: number[], v: number) => a.push(v >> 8, v & 0xff);
  const u32 = (a: number[], v: number) => a.push((v >>> 24) & 0xff, (v >>> 16) & 0xff, (v >>> 8) & 0xff, v & 0xff);
  u16(name, 0);
  u16(name, recs.length);
  u16(name, 6 + recs.length * 12);
  let off = 0;
  for (const [id, b] of recs) {
    u16(name, 3);
    u16(name, 1);
    u16(name, 0x409);
    u16(name, id);
    u16(name, b.length);
    u16(name, off);
    off += b.length;
  }
  name.push(...strings);
  const maxp: number[] = [];
  u32(maxp, 0x5000);
  u16(maxp, glyphs);
  const tables: [string, number[]][] = [
    ['maxp', maxp],
    ['name', name],
  ];
  const out: number[] = [];
  u32(out, 0x00010000);
  u16(out, tables.length);
  u16(out, 0);
  u16(out, 0);
  u16(out, 0);
  let at = 12 + tables.length * 16;
  for (const [t, b] of tables) {
    out.push(...[...t].map((c) => c.charCodeAt(0)));
    u32(out, 0);
    u32(out, at);
    u32(out, b.length);
    at += b.length;
  }
  for (const [, b] of tables) out.push(...b);
  return new Uint8Array(out).buffer;
}

// ---- FontFace and document.fonts mocks ----

class FakeFace {
  static all: FakeFace[] = [];
  static fail: unknown = null;
  resolve!: () => void;
  reject!: (e: unknown) => void;
  loaded: Promise<FakeFace>;
  constructor(
    public family: string,
    public source: string,
  ) {
    FakeFace.all.push(this);
    this.loaded = new Promise((res, rej) => {
      this.resolve = () => res(this);
      this.reject = rej;
    });
  }
  load() {
    if (FakeFace.fail !== null) this.reject(FakeFace.fail);
    return this.loaded;
  }
}

let fonts: Set<unknown>;
let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  FakeFace.all = [];
  FakeFace.fail = null;
  fonts = new Set();
  vi.stubGlobal('FontFace', FakeFace);
  Object.defineProperty(document, 'fonts', {
    configurable: true,
    value: {
      add: vi.fn((f: unknown) => fonts.add(f)),
      delete: vi.fn((f: unknown) => fonts.delete(f)),
    },
  });
  fetchMock = vi.fn(async () => new Response(new ArrayBuffer(0)));
  vi.stubGlobal('fetch', fetchMock);
  localStorage.clear();
});
afterEach(() => {
  vi.unstubAllGlobals();
  delete (document as { fonts?: unknown }).fonts;
  localStorage.clear();
});

const font = (n: string, over: Partial<Entry> = {}) => entry('/f/', n, 'font', { mime: 'font/ttf', ...over });
const A = font('Alpha.ttf');
const B = font('Beta.woff2');

async function settle() {
  for (let i = 0; i < 5; i++) await Promise.resolve();
  await new Promise((r) => setTimeout(r, 0));
  flush();
}

function mount(first: Entry = A) {
  const [cur, setCur] = createSignal<Entry>(first);
  const r = render(() => (
    <FontViewer entry={cur()} src={cur().path} siblings={[A, B]} onEnded={() => {}} setActions={() => {}} />
  ));
  const set = (e: Entry) => {
    setCur(e);
    flush();
  };
  return { ...r, set };
}

const sampleEl = () => screen.getByRole('textbox', { name: 'Sample text, editable' });
const metaText = () => document.querySelector('[data-font-meta]')?.textContent;

describe('FontFace lifecycle', () => {
  it('creates a uniquely named FontFace from the URL and adds it to document.fonts', async () => {
    mount();
    flush();
    expect(FakeFace.all).toHaveLength(1);
    const f = FakeFace.all[0];
    expect(f.source).toBe('url("/f/Alpha.ttf")');
    expect(f.family).toMatch(/^serv-font-\d+$/);
    expect(fonts.has(f)).toBe(true);
    f.resolve();
    await settle();
    const root = document.querySelector('[data-viewer=font]') as HTMLElement;
    expect(root.dataset.state).toBe('ready');
    expect((document.querySelector('.font') as HTMLElement).style.fontFamily).toContain(f.family);
  });

  it('removes the old face and adds a new one with a different family on file change', async () => {
    const { set } = mount();
    flush();
    const first = FakeFace.all[0];
    set(B);
    expect(FakeFace.all).toHaveLength(2);
    const second = FakeFace.all[1];
    expect(fonts.has(first)).toBe(false);
    expect(fonts.has(second)).toBe(true);
    expect(second.family).not.toBe(first.family);
    expect(second.source).toBe('url("/f/Beta.woff2")');
  });

  it('removes the face from document.fonts on unmount', () => {
    const { unmount } = mount();
    flush();
    const f = FakeFace.all[0];
    expect(fonts.has(f)).toBe(true);
    unmount();
    expect(document.fonts.delete).toHaveBeenCalledWith(f);
    expect(fonts.size).toBe(0);
  });

  it('escapes quotes in the URL', () => {
    mount(font('a"b.ttf'));
    flush();
    expect(FakeFace.all[0].source).toBe('url("/f/a\\"b.ttf")');
  });
});

describe('header', () => {
  it('uses the file name and format when the font names no family', async () => {
    mount(B);
    flush();
    await settle();
    expect(metaText()).toBe('Beta · WOFF2');
  });

  it('shows the family, style and glyph count read from the file', async () => {
    fetchMock.mockImplementation(async () => new Response(sfnt('Fraunces', 'Italic', 1284)));
    mount();
    flush();
    await settle();
    expect(metaText()).toBe('Fraunces · Italic · 1,284 glyphs · TTF');
  });
});

describe('sample text', () => {
  it('defaults to the pangram and fills the ramp', () => {
    mount();
    flush();
    expect(sampleEl().textContent).toBe(DEFAULT_SAMPLE);
    const rows = document.querySelectorAll('[data-ramp]');
    expect([...rows].map((r) => Number((r as HTMLElement).dataset.ramp))).toEqual([...RAMP]);
    expect(rows[0].querySelector('.ftxt')?.textContent).toBe(DEFAULT_SAMPLE);
    expect((rows[6].querySelector('.ftxt') as HTMLElement).style.fontSize).toBe('96px');
  });

  it('persists edits to serv:fontSample and restores them on the next mount', () => {
    const { unmount } = mount();
    flush();
    const el = sampleEl();
    el.textContent = 'Sphinx of black quartz';
    fireEvent.input(el);
    flush();
    expect(localStorage.getItem(SAMPLE_KEY)).toBe('Sphinx of black quartz');
    expect(document.querySelector('[data-ramp="12"] .ftxt')?.textContent).toBe('Sphinx of black quartz');
    unmount();
    mount();
    flush();
    expect(sampleEl().textContent).toBe('Sphinx of black quartz');
  });

  it('keeps the sample when the file changes', () => {
    localStorage.setItem(SAMPLE_KEY, 'Kept');
    const { set } = mount();
    flush();
    set(B);
    expect(sampleEl().textContent).toBe('Kept');
  });

  it('clearing the sample drops the stored value and the ramp shows the default', () => {
    localStorage.setItem(SAMPLE_KEY, 'Old');
    mount();
    flush();
    const el = sampleEl();
    el.textContent = '';
    fireEvent.input(el);
    flush();
    expect(localStorage.getItem(SAMPLE_KEY)).toBeNull();
    expect(document.querySelector('[data-ramp="12"] .ftxt')?.textContent).toBe(DEFAULT_SAMPLE);
  });
});

describe('size and glyphs', () => {
  it('the slider sets the sample size', () => {
    mount();
    flush();
    const slider = screen.getByLabelText('Preview size') as HTMLInputElement;
    expect(sampleEl().style.fontSize).toBe('72px');
    slider.value = '40';
    fireEvent.input(slider);
    flush();
    expect(sampleEl().style.fontSize).toBe('40px');
    expect(document.querySelector('[data-size-label]')?.textContent).toBe('40 px');
  });

  it('shows A–Z, a–z, 0–9 and punctuation in the glyph grid', () => {
    mount();
    flush();
    const cells = [...document.querySelectorAll('.gl span')].map((s) => s.textContent);
    expect(cells).toEqual(GLYPHS);
    for (const c of ['A', 'Z', 'a', 'z', '0', '9', '?', '&', '.']) expect(cells).toContain(c);
  });
});

describe('failure fallback', () => {
  it('shows the fallback with the reason when the font fails to load', async () => {
    FakeFace.fail = new DOMException('A network error occurred.', 'NetworkError');
    mount();
    flush();
    await settle();
    expect(document.querySelector('[data-viewer=fallback]')).toBeTruthy();
    expect(screen.getByRole('heading').textContent).toBe("This font couldn't be loaded");
    expect(document.querySelector('.ucard p')?.textContent).toBe(
      "The browser couldn't decode it. The file may be damaged or not a font.",
    );
    expect(document.querySelector('[data-viewer=font]')).toBeNull();
  });

  it('names the HTTP status when the download failed', async () => {
    FakeFace.fail = new DOMException('A network error occurred.', 'NetworkError');
    fetchMock.mockImplementation(async () => new Response('gone', { status: 404 }));
    mount();
    flush();
    await settle();
    expect(document.querySelector('.ucard p')?.textContent).toBe('The download failed with HTTP 404.');
  });

  it("passes on the browser's message when the file couldn't be fetched", async () => {
    FakeFace.fail = new DOMException('A network error occurred.', 'NetworkError');
    fetchMock.mockImplementation(async () => {
      throw new TypeError('Failed to fetch');
    });
    mount();
    flush();
    await settle();
    expect(document.querySelector('.ucard p')?.textContent).toBe(
      "The file couldn't be downloaded. The browser rejected the file: A network error occurred.",
    );
  });

  it('recovers when the next file loads', async () => {
    FakeFace.fail = new Error('bad');
    const { set } = mount();
    flush();
    await settle();
    expect(document.querySelector('[data-viewer=fallback]')).toBeTruthy();
    FakeFace.fail = null;
    set(B);
    expect(document.querySelector('[data-viewer=font]')).toBeTruthy();
  });

  it('shows the fallback when the browser has no FontFace', () => {
    vi.stubGlobal('FontFace', undefined);
    mount();
    flush();
    expect(screen.getByRole('heading').textContent).toBe("This font can't be previewed");
    expect(document.querySelector('.ucard p')?.textContent).toBe("This browser can't load font files.");
  });
});

describe('info', () => {
  it('maps extensions to formats', () => {
    expect(fontFormat('a.TTF')).toBe('TTF');
    expect(fontFormat('a.otf')).toBe('OTF');
    expect(fontFormat('a.woff')).toBe('WOFF');
    expect(fontFormat('a.woff2')).toBe('WOFF2');
    expect(baseName('Inter-Bold.woff2')).toBe('Inter-Bold');
  });

  it('returns nothing for bytes that are not a font', async () => {
    expect(await readFontInfo(new TextEncoder().encode('not a font at all').buffer)).toEqual({});
  });
});
