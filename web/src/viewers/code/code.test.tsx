import { fireEvent, render, screen } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import type { Entry, EntryKind } from '../../api/types';
import { theme } from '../../app/theme';
import { clearPreloads } from '../../viewer/preload';
import type { ViewerProps } from '../types';
import CodeViewer, { MAX_BYTES, WRAP_KEY } from '.';
import { clickRange, lineHash, parseLineHash, splitLines } from './lines';

const hl = vi.hoisted(() => ({ calls: [] as { lang: string | null; theme: string }[] }));
vi.mock('../../lib/highlight', async (orig) => {
  const real = await orig<typeof import('../../lib/highlight')>();
  return {
    ...real,
    highlight: (code: string, lang: string | null, t: 'light' | 'dark') => {
      hl.calls.push({ lang, theme: t });
      return real.highlight(code, lang, t);
    },
  };
});

function entry(name: string, kind: EntryKind, size: number): Entry {
  return { name, path: '/d/' + name, kind, mime: 'text/plain', size, mtime: 0, isDir: false, isSymlink: false, hidden: false };
}

function props(e: Entry): ViewerProps {
  return { entry: e, src: '/d/' + e.name, siblings: [e], onEnded() {}, setActions() {} };
}

const numbered = (n: number) => Array.from({ length: n }, (_, i) => `let v${i + 1} = ${i + 1};`).join('\n') + '\n';

let fetchMock: ReturnType<typeof vi.fn>;
function serve(body: string | ((url: string, init?: RequestInit) => Response)) {
  fetchMock = vi.fn(async (url: string, init?: RequestInit) =>
    typeof body === 'string' ? new Response(body) : body(url, init),
  );
  vi.stubGlobal('fetch', fetchMock);
}

const settle = async () => {
  for (let i = 0; i < 5; i++) {
    await new Promise((r) => setTimeout(r, 0));
    flush();
  }
};

beforeEach(() => {
  hl.calls = [];
  localStorage.clear();
  history.replaceState(null, '', '/d/a.rs?view');
  theme().setMode('light');
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  clearPreloads();
});

describe('line hash', () => {
  it('parses a single line and a range', () => {
    expect(parseLineHash('#L10')).toEqual({ start: 10, end: 10 });
    expect(parseLineHash('#L10-20')).toEqual({ start: 10, end: 20 });
    expect(parseLineHash('#L10-L20')).toEqual({ start: 10, end: 20 });
    expect(parseLineHash('#L20-10')).toEqual({ start: 10, end: 20 });
    expect(parseLineHash('')).toBeNull();
    expect(parseLineHash('#L0')).toBeNull();
    expect(parseLineHash('#intro')).toBeNull();
  });

  it('writes a single line and a range', () => {
    expect(lineHash({ start: 10, end: 10 })).toBe('#L10');
    expect(lineHash({ start: 10, end: 20 })).toBe('#L10-20');
  });

  it('extends a shift-click from the anchor', () => {
    expect(clickRange(7, false, 3)).toEqual({ start: 7, end: 7 });
    expect(clickRange(20, true, 10)).toEqual({ start: 10, end: 20 });
    expect(clickRange(4, true, 10)).toEqual({ start: 4, end: 10 });
    expect(clickRange(4, true, null)).toEqual({ start: 4, end: 4 });
  });

  it('drops the empty line after a final newline', () => {
    expect(splitLines('a\nb\n')).toEqual(['a', 'b']);
    expect(splitLines('a\r\nb')).toEqual(['a', 'b']);
    expect(splitLines('')).toEqual(['']);
  });
});

describe('code viewer', () => {
  it('renders a gutter and highlighted lines', async () => {
    serve('fn main() {\n    println!("<hi>");\n}\n');
    const { container } = render(() => <CodeViewer {...props(entry('a.rs', 'code', 40))} />);
    await vi.waitFor(() => expect(container.querySelector('pre span[style]')).not.toBeNull());
    const rows = container.querySelectorAll('.cl');
    expect(rows).toHaveLength(3);
    expect([...container.querySelectorAll('.ln')].map((e) => e.textContent)).toEqual(['1', '2', '3']);
    expect(rows[1].querySelector('pre')?.textContent).toBe('    println!("<hi>");');
    expect(screen.getByText('Rust')).toHaveClass('chip');
    expect(screen.getByText(/^3 lines/)).toBeInTheDocument();
    expect(hl.calls).toEqual([{ lang: 'rust', theme: 'light' }]);
  });

  it('sets #L10 on click and #L10-20 on shift-click with replaceState', async () => {
    serve(numbered(30));
    const replace = vi.spyOn(history, 'replaceState');
    const { container } = render(() => <CodeViewer {...props(entry('a.rs', 'code', 500))} />);
    await vi.waitFor(() => expect(container.querySelectorAll('.cl')).toHaveLength(30));
    const ln = (n: number) => container.querySelector(`.cl[data-line="${n}"] .ln`) as HTMLElement;

    fireEvent.click(ln(10));
    flush();
    expect(replace).toHaveBeenLastCalledWith(null, '', '#L10');
    expect(location.hash).toBe('#L10');
    expect(container.querySelectorAll('.cl.hi')).toHaveLength(1);
    expect(screen.getByText(/selected/)).toHaveTextContent('Line 10 selected');

    fireEvent.click(ln(20), { shiftKey: true });
    flush();
    expect(location.hash).toBe('#L10-20');
    const hi = [...container.querySelectorAll('.cl.hi')].map((e) => Number((e as HTMLElement).dataset.line));
    expect(hi).toEqual([10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20]);
    expect(screen.getByText(/selected/)).toHaveTextContent('Lines 10–20 selected');
  });

  it('highlights the hash range and scrolls it into view on load and on hashchange', async () => {
    const scrolled: string[] = [];
    Element.prototype.scrollIntoView = vi.fn(function (this: Element) {
      scrolled.push((this as HTMLElement).dataset.line ?? '');
    });
    history.replaceState(null, '', '#L40-45');
    serve(numbered(100));
    const { container } = render(() => <CodeViewer {...props(entry('a.rs', 'code', 2000))} />);
    await vi.waitFor(() => expect(scrolled).toEqual(['40']));
    expect(container.querySelectorAll('.cl.hi')).toHaveLength(6);

    history.replaceState(null, '', '#L77');
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    await settle();
    expect(scrolled).toEqual(['40', '77']);
    expect([...container.querySelectorAll('.cl.hi')].map((e) => (e as HTMLElement).dataset.line)).toEqual(['77']);

    // A click changes the range without scrolling.
    fireEvent.click(container.querySelector('.cl[data-line="3"] .ln') as HTMLElement);
    await settle();
    expect(scrolled).toEqual(['40', '77']);
  });

  it('re-highlights when the theme changes', async () => {
    serve('const a = 1;\n');
    const { container } = render(() => <CodeViewer {...props(entry('a.ts', 'code', 20))} />);
    const pre = () => container.querySelector('.cl pre') as HTMLElement;
    await vi.waitFor(() => expect(pre().querySelector('span[style]')).not.toBeNull());
    const light = pre().innerHTML;

    theme().setMode('dark');
    flush();
    await vi.waitFor(() => expect(pre().innerHTML).not.toBe(light));
    expect(hl.calls.map((c) => c.theme)).toEqual(['light', 'dark']);
    expect(pre().textContent).toBe('const a = 1;');
  });

  it('renders big files as plain virtualized lines without highlighting', async () => {
    serve(numbered(25_000));
    const { container } = render(() => <CodeViewer {...props(entry('big.rs', 'code', 400_000))} />);
    await vi.waitFor(() => expect(container.querySelector('.code[data-plain]')).not.toBeNull());
    await settle();
    const rows = container.querySelectorAll('.cl');
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.length).toBeLessThan(200);
    expect(container.querySelector('.cl[data-line="1"] pre')?.textContent).toBe('let v1 = 1;');
    expect(container.querySelector('pre span[style]')).toBeNull();
    expect(screen.getByText(/^25,000 lines/)).toBeInTheDocument();
    expect(hl.calls).toEqual([]);
  });

  it('treats files over 1 MB as plain even with few lines', async () => {
    serve('x'.repeat(1_100_000));
    const { container } = render(() => <CodeViewer {...props(entry('min.js', 'code', 1_100_000))} />);
    await vi.waitFor(() => expect(container.querySelector('.code[data-plain]')).not.toBeNull());
    expect(hl.calls).toEqual([]);
  });

  it('fetches the first 10 MB with a Range header and shows a truncation notice', async () => {
    serve((_url, init) => {
      const h = new Headers(init?.headers);
      expect(h.get('Range')).toBe(`bytes=0-${MAX_BYTES - 1}`);
      return new Response('line one\nline two\n', { status: 206 });
    });
    const { container } = render(() => <CodeViewer {...props(entry('huge.log', 'text', 50 * 1024 * 1024))} />);
    await vi.waitFor(() => expect(container.querySelector('[data-truncated]')).not.toBeNull());
    expect(container.querySelector('[data-truncated]')).toHaveTextContent(/Showing the first 10(\.0)? MB of 50(\.0)? MB/);
    expect(container.querySelectorAll('.cl')).toHaveLength(2);
  });

  it('caps a body that ignores Range at 10 MB', async () => {
    const chunk = 'a'.repeat(1024 * 1024 - 1) + '\n';
    serve(() => new Response(chunk.repeat(11)));
    // Size unknown to the listing (0), as with some zip entries.
    const { container } = render(() => <CodeViewer {...props(entry('z.txt', 'text', 0))} />);
    await vi.waitFor(() => expect(container.querySelector('[data-truncated]')).not.toBeNull(), { timeout: 5000 });
  });

  it('does not show the notice for small files', async () => {
    serve('hello\n');
    const { container } = render(() => <CodeViewer {...props(entry('a.txt', 'text', 6))} />);
    await vi.waitFor(() => expect(container.querySelectorAll('.cl')).toHaveLength(1));
    expect(container.querySelector('[data-truncated]')).toBeNull();
    expect(fetchMock.mock.calls[0][1]?.headers).toEqual({ 'X-Serv-UI': '1' });
  });

  it('shows text kinds without a grammar', async () => {
    serve('plain <b>text</b>\n');
    const { container } = render(() => <CodeViewer {...props(entry('notes.txt', 'text', 18))} />);
    await vi.waitFor(() => expect(container.querySelectorAll('.cl')).toHaveLength(1));
    await settle();
    expect(screen.getByText('Plain text')).toHaveClass('chip');
    expect(container.querySelector('.cl pre')?.innerHTML).toBe('plain &lt;b&gt;text&lt;/b&gt;');
    expect(hl.calls).toEqual([]);
  });

  it('aborts the fetch when the file changes', async () => {
    const signals: AbortSignal[] = [];
    serve((url, init) => {
      signals.push(init!.signal!);
      return new Response(url === '/d/b.rs' ? 'b\n' : 'a\n');
    });
    // Keep the first fetch pending so the change aborts it.
    fetchMock.mockImplementationOnce((_u: string, init?: RequestInit) => {
      signals.push(init!.signal!);
      return new Promise(() => {});
    });
    const [e, setE] = createSignal(entry('a.rs', 'code', 2));
    const { container } = render(() => <CodeViewer {...props(e())} />);
    await settle();
    setE(entry('b.rs', 'code', 2));
    flush();
    await vi.waitFor(() => expect(container.querySelector('.cl pre')?.textContent).toBe('b'));
    expect(signals[0].aborted).toBe(true);
    expect(signals[1].aborted).toBe(false);
  });

  it('persists the wrap toggle', async () => {
    serve('x\n');
    const { container } = render(() => <CodeViewer {...props(entry('a.rs', 'code', 2))} />);
    const sw = screen.getByRole('switch', { name: 'Wrap' });
    expect(sw).toHaveAttribute('aria-checked', 'false');
    fireEvent.click(sw);
    flush();
    expect(sw).toHaveAttribute('aria-checked', 'true');
    expect(container.querySelector('.cv')).toHaveClass('wrap');
    expect(localStorage.getItem(WRAP_KEY)).toBe('1');
  });

  it('copies the file text', async () => {
    serve('copy me\n');
    const write = vi.fn(async () => {});
    vi.stubGlobal('isSecureContext', true);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: write }, configurable: true });
    render(() => <CodeViewer {...props(entry('a.rs', 'code', 8))} />);
    const btn = screen.getByRole('button', { name: 'Copy file' });
    await vi.waitFor(() => expect(btn).not.toBeDisabled());
    fireEvent.click(btn);
    await vi.waitFor(() => expect(write).toHaveBeenCalledWith('copy me\n'));
  });

  it('falls back when the fetch fails', async () => {
    serve(() => new Response('nope', { status: 500 }));
    render(() => <CodeViewer {...props(entry('a.rs', 'code', 2))} />);
    await vi.waitFor(() => expect(screen.getByRole('heading')).toHaveTextContent("Couldn't load a.rs"));
  });
});

describe('code viewer, plain path', () => {
  it('scrolls the virtualizer to the hash range', async () => {
    // jsdom has no layout: give the scroller a height to scroll, move scrollTop and fire the
    // event the virtualizer listens for.
    const sh = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollHeight')!;
    Object.defineProperty(Element.prototype, 'scrollHeight', { get: () => 25_000 * 24, configurable: true });
    onTestFinished(() => {
      Object.defineProperty(Element.prototype, 'scrollHeight', sh);
    });
    const scrollTo = vi.fn(function (this: HTMLElement, o: ScrollToOptions) {
      Object.defineProperty(this, 'scrollTop', { value: o.top ?? 0, configurable: true });
      this.dispatchEvent(new Event('scroll'));
    });
    Element.prototype.scrollTo = scrollTo as unknown as typeof Element.prototype.scrollTo;
    history.replaceState(null, '', '#L20000');
    serve(numbered(25_000));
    const { container } = render(() => <CodeViewer {...props(entry('big.rs', 'code', 400_000))} />);
    await vi.waitFor(() => expect(container.querySelector('.cl[data-line="20000"]')).not.toBeNull());
    expect(container.querySelector('.cl[data-line="20000"]')).toHaveClass('hi');
    expect(container.querySelector('.cl[data-line="1"]')).toBeNull();
    expect(scrollTo).toHaveBeenCalled();
  });
});
