import { render } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Browser, hashName } from '.';
import { setFilter } from './order';
import { remember } from './selection';
import { entry, fakeLayout, go, listing, press, resetAll, settle, stubServer } from './testutil';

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

const selected = (c: HTMLElement) => c.querySelector('[aria-selected=true]')?.getAttribute('data-path') ?? null;

const D = '/d/';
const basic = () =>
  listing(D, [
    entry(D, 'a.txt'),
    entry(D, 'b.txt'),
    entry(D, 'my file #2.txt'),
    entry(D, 'pic.png', 'image', { mime: 'image/png' }),
    entry(D, 'sub', 'directory'),
  ]);
// The server leaves hidden files out unless hidden=1.
const withHidden = () => listing(D, [...basic().entries, entry(D, '.secret')]);

async function mount(url: string) {
  stubServer({ lists: { [D]: basic() }, hiddenLists: { [D]: withHidden() } });
  go(url);
  const r = render(() => <Browser />);
  await settle();
  return r;
}

describe('hashName', () => {
  it('decodes the hash, and gives null for empty or malformed ones', () => {
    expect(hashName('#a%20b%23c')).toBe('a b#c');
    expect(hashName('')).toBeNull();
    expect(hashName('#')).toBeNull();
    expect(hashName('#%E0%A4%A')).toBeNull();
  });
});

describe('selection from the URL hash', () => {
  it('selects the named entry when the listing loads', async () => {
    const { container } = await mount('/d/#b.txt');
    expect(selected(container)).toBe('/d/b.txt');
  });

  it('wins over the remembered selection', async () => {
    remember(D, '/d/a.txt');
    const { container } = await mount('/d/#pic.png');
    expect(selected(container)).toBe('/d/pic.png');
  });

  it('follows a hash change while mounted, and leaves the hash alone', async () => {
    const { container } = await mount(D);
    expect(selected(container)).toBeNull();
    go('/d/#sub');
    await settle();
    expect(selected(container)).toBe('/d/sub/');
    expect(location.hash).toBe('#sub');
    // Keyboard selection still works afterwards.
    press('j');
    expect(selected(container)).not.toBe('/d/sub/');
    expect(location.hash).toBe('#sub');
  });

  it('decodes names with spaces and #', async () => {
    const { container } = await mount('/d/#' + encodeURIComponent('my file #2.txt'));
    expect(selected(container)).toBe('/d/my file #2.txt');
  });

  it('keeps normal selection for an unknown name', async () => {
    remember(D, '/d/a.txt');
    const { container } = await mount('/d/#nope.txt');
    expect(selected(container)).toBe('/d/a.txt');
  });

  it('keeps normal selection for a malformed escape, without throwing', async () => {
    remember(D, '/d/a.txt');
    const { container } = await mount('/d/#%E0%A4%A');
    expect(selected(container)).toBe('/d/a.txt');
    expect(container.querySelectorAll('[role=option]').length).toBeGreaterThan(0);
  });

  it('selects nothing for a hidden file while hidden files are off', async () => {
    const { container } = await mount('/d/#.secret');
    expect(selected(container)).toBeNull();
    expect(container.querySelector('[data-path="/d/.secret"]')).toBeNull();
  });

  it('selects nothing for an entry the type filter leaves out', async () => {
    const { container } = await mount(D);
    setFilter('images');
    flush();
    go('/d/#a.txt');
    await settle();
    expect(selected(container)).toBeNull();
  });

  it('scrolls the named entry into view', async () => {
    const big = listing(
      D,
      Array.from({ length: 5000 }, (_, i) => entry(D, `f${String(i).padStart(4, '0')}.txt`)),
    );
    vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(5000 * 42 + 36);
    stubServer({ lists: { [D]: big } });
    go(D);
    const { container } = render(() => <Browser />);
    await settle();
    const scroller = container.querySelector('.scroll') as HTMLElement;
    const spy = vi.fn((o: ScrollToOptions) => {
      scroller.scrollTop = o.top ?? 0;
      scroller.dispatchEvent(new Event('scroll'));
    });
    scroller.scrollTo = spy as unknown as typeof scroller.scrollTo;
    go('/d/#f4990.txt');
    await settle();
    expect(spy).toHaveBeenCalled();
    expect(selected(container)).toBe('/d/f4990.txt');
  });
});
