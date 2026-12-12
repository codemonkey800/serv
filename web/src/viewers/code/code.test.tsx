import { cleanup, fireEvent, render, screen } from '@solidjs/testing-library';
import { Show } from '@solidjs/web';
import { createSignal, flush } from 'solid-js';
import { press } from '../../browser/testutil';
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import type { Entry, EntryKind } from '../../api/types';
import { theme } from '../../app/theme';
import { clearPreloads } from '../../viewer/preload';
import type { EditProps, ViewerProps } from '../types';
import { ToastHost } from '../../lib/toast';
import CodeViewer, { MAX_BYTES, WRAP_KEY } from '.';
import { clickRange, editorLine, lineHash, parseLineHash, PLAIN_LINES, splitLines } from './lines';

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

function props(e: Entry, edit?: EditProps): ViewerProps {
  return { entry: e, src: '/d/' + e.name, siblings: [e], onEnded() {}, setActions() {}, edit };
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

describe('editorLine', () => {
  it('is the line itself without lone CRs', () => {
    expect(editorLine(splitLines('a\r\nb\nc\n'), 3)).toBe(3);
  });

  it('adds each lone CR in the rows above', () => {
    // Rows: "a\rb" (two editor lines), "c", "d".
    expect(editorLine(splitLines('a\rb\nc\nd\n'), 1)).toBe(1);
    expect(editorLine(splitLines('a\rb\nc\nd\n'), 2)).toBe(3);
    expect(editorLine(splitLines('a\rb\nc\nd\n'), 3)).toBe(4);
  });
});

describe('edit mode', () => {
  /** Serves `body` for GET and answers a PUT with the text it carried, as the server would. */
  function disk(body: string) {
    const state = { body, gets: 0, puts: [] as string[] };
    vi.stubGlobal(
      'fetch',
      vi.fn(async (_url: string, init?: RequestInit) => {
        if (init?.method === 'PUT') {
          state.body = String(init.body);
          state.puts.push(state.body);
          const e = { ...entry('a.rs', 'code', state.body.length), mtime: 5 };
          return new Response(JSON.stringify(e), { headers: { ETag: '"v2"', 'Content-Type': 'application/json' } });
        }
        state.gets++;
        return new Response(state.body, { headers: { ETag: '"v1"' } });
      }),
    );
    return state;
  }
  const editProps = (over: Partial<EditProps> = {}): EditProps => ({
    maxBytes: 1024,
    onSaved: vi.fn(),
    setDirty: vi.fn(),
    ...over,
  });

  it('has no Edit button without edit props', async () => {
    serve('x\n');
    render(() => <CodeViewer {...props(entry('a.rs', 'code', 2))} />);
    await settle();
    expect(document.querySelector('[data-action="edit"]')).toBeNull();
  });

  it('disables Edit over the cap, with the reason', async () => {
    serve('x\n');
    render(() => <CodeViewer {...props(entry('a.rs', 'code', 5000), editProps())} />);
    await settle();
    const b = document.querySelector('[data-action="edit"]') as HTMLButtonElement;
    expect(b.disabled).toBe(true);
    expect(b.title).toMatch(/read-only/);
    press('e');
    await settle();
    expect(document.querySelector('[data-editor]')).toBeNull();
  });

  it('swaps the viewer for the editor, on the button and on E, and Done goes back', async () => {
    disk('let a = 1;\n');
    const { container } = render(() => <CodeViewer {...props(entry('a.rs', 'code', 11), editProps())} />);
    await settle();
    fireEvent.click(document.querySelector('[data-action="edit"]')!);
    await vi.waitFor(() => expect(screen.getByLabelText('Edit a.rs')).toBeInTheDocument());
    expect(container.querySelector('.cv')).toHaveAttribute('hidden');
    fireEvent.click(document.querySelector('[data-action="done"]')!);
    await settle();
    expect(document.querySelector('[data-editor]')).toBeNull();
    expect(container.querySelector('.cv')).not.toHaveAttribute('hidden');
  });

  describe('opens where the viewer was', () => {
    const ROW = 20;
    /** Lays the viewer's rows out at `ROW` px each, with `scrolled` px off the top of the scroller. */
    function layout(scrolled: number) {
      const scroller = document.querySelector('.code') as HTMLElement;
      vi.spyOn(scroller, 'getBoundingClientRect').mockReturnValue({ top: 0, height: 400, width: 600, bottom: 400, left: 0, right: 600, x: 0, y: 0 } as DOMRect);
      for (const row of scroller.querySelectorAll<HTMLElement>('.cl[data-line]')) {
        const top = (Number(row.dataset.line) - 1) * ROW - scrolled;
        vi.spyOn(row, 'getBoundingClientRect').mockReturnValue({ top, height: ROW, width: 600, bottom: top + ROW, left: 0, right: 600, x: 0, y: top } as DOMRect);
      }
    }
    const text = numbered(40);
    const lineStart = (n: number) => splitLines(text).slice(0, n - 1).reduce((a, l) => a + l.length + 1, 0);
    const open = async (e: Entry, scrolled: number, how: 'click' | 'key') => {
      disk(text);
      render(() => <CodeViewer {...props(e, editProps({ maxBytes: 1 << 20 }))} />);
      await settle();
      layout(scrolled);
      if (how === 'click') fireEvent.click(document.querySelector('[data-action="edit"]')!);
      else press('e');
      const field = (await vi.waitFor(() => screen.getByLabelText(`Edit ${e.name}`))) as HTMLTextAreaElement;
      await settle();
      return field;
    };

    it('puts the caret at the start of the top line, on the Edit button', async () => {
      const field = await open(entry('a.rs', 'code', text.length), 4 * ROW, 'click');
      expect(field.selectionStart).toBe(lineStart(5));
      expect(field.selectionEnd).toBe(lineStart(5));
    });

    it('does the same on the E key', async () => {
      const field = await open(entry('a.rs', 'code', text.length), 4 * ROW, 'key');
      expect(field.selectionStart).toBe(lineStart(5));
    });

    it('opens at the start when the viewer is at the top', async () => {
      const field = await open(entry('a.rs', 'code', text.length), 0, 'click');
      expect(field.selectionStart).toBe(0);
      expect(field.selectionEnd).toBe(0);
    });

    it('does the same for a text file', async () => {
      const field = await open(entry('a.txt', 'text', text.length), 9 * ROW, 'click');
      expect(field.selectionStart).toBe(lineStart(10));
    });

    it('counts lone CR line endings as lines, as the editor does', async () => {
      const crText = Array.from({ length: 12 }, (_, i) => `r${i + 1}`).join('\r\n').replace('r4\r\n', 'r4\r').replace('r6\r\n', 'r6\r') + '\n';
      disk(crText);
      const e = entry('a.rs', 'code', crText.length);
      render(() => <CodeViewer {...props(e, editProps({ maxBytes: 1 << 20 }))} />);
      await settle();
      // The viewer's row 6 is "r8"; the two lone CRs above it make it line 8 of the editor's text.
      expect(splitLines(crText)[5]).toBe('r8');
      layout(5 * ROW);
      fireEvent.click(document.querySelector('[data-action="edit"]')!);
      const field = (await vi.waitFor(() => screen.getByLabelText('Edit a.rs'))) as HTMLTextAreaElement;
      await settle();
      expect(field.value.slice(field.selectionStart).startsWith('r8')).toBe(true);
    });

    it('does not move the caret when E is pressed again while editing', async () => {
      const field = await open(entry('a.rs', 'code', text.length), 4 * ROW, 'click');
      field.setSelectionRange(3, 3);
      // The viewer is hidden now; its rows would measure as the top of the file.
      layout(0);
      press('e');
      await settle();
      expect(field.selectionStart).toBe(3);
    });
  });

  describe('hands the editor its language, wrap and highlighted lines', () => {
    const edit = async (e: Entry, body: string) => {
      disk(body);
      render(() => <CodeViewer {...props(e, editProps({ maxBytes: 1 << 20 }))} />);
      await settle();
      fireEvent.click(document.querySelector('[data-action="edit"]')!);
      const field = (await vi.waitFor(() => screen.getByLabelText(`Edit ${e.name}`))) as HTMLTextAreaElement;
      await settle();
      return field;
    };

    it('draws the backdrop for a highlighted code file', async () => {
      const e = entry('a.rs', 'code', 9);
      await edit(e, 'fn a() {}\n');
      expect(document.querySelector('[data-editor] .hl')).not.toBeNull();
      expect(document.querySelector('[data-editor] .pane')).toHaveClass('over');
    });

    it('keeps a text file as the bare field', async () => {
      const e = entry('a.txt', 'text', 6);
      await edit(e, 'hello\n');
      expect(document.querySelector('[data-editor] .hl')).toBeNull();
      expect(document.querySelector('[data-editor] .pane')).not.toHaveClass('over');
    });

    it('keeps a file over the line limit as the bare field', async () => {
      const body = 'x\n'.repeat(PLAIN_LINES + 1);
      const e = entry('big.rs', 'code', body.length);
      await edit(e, body);
      expect(document.querySelector('[data-editor] .hl')).toBeNull();
    });

    it('follows the Wrap switch for code and always wraps text', async () => {
      localStorage.setItem(WRAP_KEY, '1');
      const a = await edit(entry('a.rs', 'code', 2), 'x\n');
      expect(a.getAttribute('wrap')).toBe('soft');
      cleanup();
      localStorage.setItem(WRAP_KEY, '0');
      const b = await edit(entry('a.rs', 'code', 2), 'x\n');
      expect(b.getAttribute('wrap')).toBe('off');
      cleanup();
      const t = await edit(entry('a.txt', 'text', 2), 'x\n');
      expect(t.getAttribute('wrap')).toBe('soft');
    });
  });

  it('opens on the E key', async () => {
    disk('x\n');
    render(() => <CodeViewer {...props(entry('a.rs', 'code', 2), editProps())} />);
    await settle();
    press('e');
    await vi.waitFor(() => expect(screen.getByLabelText('Edit a.rs')).toBeInTheDocument());
  });

  it('shows the saved text on leaving, without fetching the file again, and clears the dirty lock', async () => {
    const d = disk('old\n');
    const [e, setE] = createSignal(entry('a.rs', 'code', 4));
    const setDirty = vi.fn();
    const onSaved = vi.fn((saved: Entry) => setE(saved));
    const { container } = render(() => (
      <>
        <CodeViewer {...props(e(), editProps({ setDirty, onSaved }))} />
        <ToastHost />
      </>
    ));
    await settle();
    expect(container.querySelector('.cl pre')?.textContent).toBe('old');
    press('e');
    const field = (await vi.waitFor(() => screen.getByLabelText('Edit a.rs'))) as HTMLTextAreaElement;
    await settle();
    fireEvent.input(field, { target: { value: 'brand new\n' } });
    await settle();
    expect(setDirty).toHaveBeenLastCalledWith(true);
    fireEvent.click(document.querySelector('[data-action="save"]')!);
    await settle();
    expect(d.puts).toEqual(['brand new\n']);
    expect(onSaved).toHaveBeenCalledTimes(1);
    expect(setDirty).toHaveBeenLastCalledWith(false);
    const getsAfterSave = d.gets;
    fireEvent.click(document.querySelector('[data-action="done"]')!);
    await settle();
    expect(setDirty).toHaveBeenLastCalledWith(false);
    expect(container.querySelector('.cl pre')?.textContent).toBe('brand new');
    // Only the editor's own cache refresh read the file after the save; the viewer took the text.
    expect(d.gets).toBe(getsAfterSave);
    expect(container.querySelector('.meta')?.textContent).toContain('1 line');
  });

  it('does not re-highlight the whole file behind the editor after a save, only when editing ends', async () => {
    disk('old\n');
    const [e, setE] = createSignal(entry('a.rs', 'code', 4));
    render(() => (
      <>
        <CodeViewer {...props(e(), editProps({ onSaved: (saved: Entry) => setE(saved) }))} />
        <ToastHost />
      </>
    ));
    await settle();
    const first = hl.calls.length;
    expect(first).toBeGreaterThan(0);
    press('e');
    const field = (await vi.waitFor(() => screen.getByLabelText('Edit a.rs'))) as HTMLTextAreaElement;
    await settle();
    fireEvent.input(field, { target: { value: 'brand new\n' } });
    await settle();
    fireEvent.click(document.querySelector('[data-action="save"]')!);
    await settle();
    expect(hl.calls).toHaveLength(first);
    fireEvent.click(document.querySelector('[data-action="done"]')!);
    await settle();
    expect(hl.calls.length).toBeGreaterThan(first);
  });

  it('does not highlight again after an edit session that changed nothing', async () => {
    disk('old\n');
    render(() => <CodeViewer {...props(entry('a.rs', 'code', 4), editProps())} />);
    await settle();
    const first = hl.calls.length;
    press('e');
    await vi.waitFor(() => expect(screen.getByLabelText('Edit a.rs')).toBeInTheDocument());
    await settle();
    fireEvent.click(document.querySelector('[data-action="done"]')!);
    await settle();
    expect(hl.calls).toHaveLength(first);
  });

  it('clears the dirty lock when the editor goes away with unsaved changes', async () => {
    disk('old\n');
    const setDirty = vi.fn();
    const [on, setOn] = createSignal(true);
    render(() => (
      <Show when={on()}>
        <CodeViewer {...props(entry('a.rs', 'code', 4), editProps({ setDirty }))} />
      </Show>
    ));
    await settle();
    press('e');
    const field = (await vi.waitFor(() => screen.getByLabelText('Edit a.rs'))) as HTMLTextAreaElement;
    await settle();
    fireEvent.input(field, { target: { value: 'changed\n' } });
    await settle();
    expect(setDirty).toHaveBeenLastCalledWith(true);
    setOn(false);
    flush();
    await settle();
    expect(setDirty).toHaveBeenLastCalledWith(false);
  });
});
