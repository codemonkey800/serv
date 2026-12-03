import { fireEvent, render, screen } from '@solidjs/testing-library';
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import type { Entry } from '../../api/types';
import { theme } from '../../app/theme';
import type { ViewerAction, ViewerProps } from '../types';
import { findIn, itemRanges, normalizeQuery, pageText, stepMatch } from './find';
import PdfViewer, { INITIAL_RECT } from './index';
import { INVERT_KEY, resetInvert } from './invert';
import { CSS_UNITS, fitZoom, pageAt, pageTops, stepZoom } from './layout';

const h = vi.hoisted(() => {
  /** Renders one span per text item, like pdf.js's TextLayer, without measuring anything. */
  class FakeTextLayer {
    textDivs: HTMLElement[] = [];
    textContentItemsStr: string[] = [];
    private o: { textContentSource: { items: { str?: string }[] }; container: HTMLElement };
    constructor(o: { textContentSource: { items: { str?: string }[] }; container: HTMLElement }) {
      this.o = o;
    }
    async render() {
      for (const it of this.o.textContentSource.items) {
        if (it.str === undefined) continue;
        const s = document.createElement('span');
        s.textContent = it.str;
        this.textDivs.push(s);
        this.textContentItemsStr.push(it.str);
        this.o.container.append(s);
      }
    }
    cancel() {}
  }
  return { getDocument: vi.fn(), FakeTextLayer };
});

vi.mock('pdfjs-dist', () => ({
  getDocument: h.getDocument,
  GlobalWorkerOptions: {},
  PasswordResponses: { NEED_PASSWORD: 1, INCORRECT_PASSWORD: 2 },
  TextLayer: h.FakeTextLayer,
}));

const W = 612;
const H = 792;

function fakePage(strs: string[]) {
  return {
    getViewport: ({ scale }: { scale: number }) => ({ width: W * scale, height: H * scale, scale }),
    render: vi.fn(() => ({ promise: Promise.resolve(), cancel: vi.fn() })),
    getTextContent: vi.fn(async () => ({ items: strs.map((str) => ({ str, hasEOL: false })), styles: {} })),
  };
}

function fakeDoc(texts: string[][], outline: unknown[] | null = null) {
  const pages = texts.map(fakePage);
  return {
    numPages: texts.length,
    pages,
    getPage: vi.fn(async (n: number) => pages[n - 1]),
    getOutline: vi.fn(async () => outline),
    getDestination: vi.fn(async () => null),
    getPageIndex: vi.fn(async () => 1),
    destroy: vi.fn(),
  };
}

interface Task {
  promise: Promise<unknown>;
  onPassword: ((update: (pw: string) => void, reason: number) => void) | null;
  destroy: () => void;
}

function serve(doc: unknown): Task {
  const task: Task = { promise: Promise.resolve(doc), onPassword: null, destroy: vi.fn() };
  h.getDocument.mockReturnValue(task);
  return task;
}

const blank = (n: number) => Array.from({ length: n }, () => [] as string[]);

function entry(name = 'doc.pdf'): Entry {
  return { name, path: '/' + name, isDir: false, size: 5000, mtime: 0, mime: 'application/pdf', kind: 'pdf' } as Entry;
}
function props(over: Partial<ViewerProps> = {}): ViewerProps {
  const e = entry();
  return { entry: e, src: '/doc.pdf', siblings: [e], onEnded() {}, setActions() {}, ...over };
}

/** jsdom has no scrolling: record scrollTo calls, move scrollTop and fire scroll. */
function stubScroll() {
  const orig = Element.prototype.scrollTo;
  const scrollTo = vi.fn(function (this: HTMLElement, o: ScrollToOptions) {
    Object.defineProperty(this, 'scrollTop', { value: o.top ?? 0, configurable: true });
    this.dispatchEvent(new Event('scroll'));
  });
  Element.prototype.scrollTo = scrollTo as unknown as typeof Element.prototype.scrollTo;
  onTestFinished(() => {
    Element.prototype.scrollTo = orig;
  });
  return scrollTo;
}

const fitWidth = fitZoom('width', { w: W, h: H }, { w: INITIAL_RECT.width, h: INITIAL_RECT.height });

beforeEach(() => {
  h.getDocument.mockReset();
  localStorage.clear();
  resetInvert();
});
afterEach(() => {
  theme().setMode('system');
  localStorage.clear();
  resetInvert();
});

describe('pdf layout', () => {
  it('fits the page width inside the padding', () => {
    // 1024 wide, 20px padding each side: 984px for a 612pt (816px) page.
    expect(fitZoom('width', { w: 612, h: 792 }, { w: 1024, h: 720 })).toBeCloseTo(984 / 816, 6);
    // Phones use 8px padding.
    expect(fitZoom('width', { w: 612, h: 792 }, { w: 390, h: 700 })).toBeCloseTo(374 / 816, 6);
  });

  it('fits the whole page by the tighter side', () => {
    expect(fitZoom('page', { w: 612, h: 792 }, { w: 1024, h: 720 })).toBeCloseTo(680 / (792 * CSS_UNITS), 6);
    // A landscape page in a tall box is bound by width.
    expect(fitZoom('page', { w: 792, h: 612 }, { w: 800, h: 2000 })).toBeCloseTo(760 / (792 * CSS_UNITS), 6);
  });

  it('steps through preset zoom levels', () => {
    expect(stepZoom(1, 1)).toBe(1.1);
    expect(stepZoom(1, -1)).toBe(0.9);
    expect(stepZoom(1.206, 1)).toBe(1.25);
    expect(stepZoom(0.25, -1)).toBe(0.25);
  });

  it('places pages and finds the one at an offset', () => {
    const tops = pageTops([{ w: 72, h: 72 }, { w: 72, h: 144 }, { w: 72, h: 72 }], 0.75, 20);
    // 72pt at 75% is 72px; gaps are 16px.
    expect(tops).toEqual([20, 108, 268, 360]);
    expect(pageAt(tops, 0)).toBe(0);
    expect(pageAt(tops, 120)).toBe(1);
    expect(pageAt(tops, 10_000)).toBe(2);
  });
});

describe('pdf find helpers', () => {
  it('matches across items, ignoring case', () => {
    const pt = pageText([{ str: 'Hello wor' }, { str: 'ld', hasEOL: true }, {}, { str: 'HELLO' }]);
    const ms = findIn(pt, normalizeQuery('  hello  '), 0);
    expect(ms.map((m) => m.start)).toEqual([0, 12]);
    const across = findIn(pt, 'world', 0)[0];
    expect(itemRanges(pt, across.start, across.end)).toEqual([
      { item: 0, from: 6, to: 9 },
      { item: 1, from: 0, to: 2 },
    ]);
  });

  it('wraps when stepping', () => {
    expect(stepMatch(-1, 3, 1)).toBe(0);
    expect(stepMatch(2, 3, 1)).toBe(0);
    expect(stepMatch(0, 3, -1)).toBe(2);
    expect(stepMatch(0, 0, 1)).toBe(-1);
  });
});

describe('pdf viewer', () => {
  it('opens the raw URL with pdf.js and renders only the pages near the viewport', async () => {
    const doc = fakeDoc(blank(200));
    serve(doc);
    const { container } = render(() => <PdfViewer {...props()} />);
    await vi.waitFor(() => expect(container.querySelector('.ppage[data-page="1"] canvas')).not.toBeNull());
    expect(h.getDocument.mock.calls[0][0].url).toBe(new URL('/doc.pdf', location.href).href);
    const shown = [...container.querySelectorAll('.ppage')].map((p) => Number((p as HTMLElement).dataset.page));
    // One 1273px page fills the 720px view; the virtualizer adds one page of overscan.
    expect(shown).toEqual([1, 2]);
    const asked = doc.getPage.mock.calls.map((c) => c[0]);
    expect(Math.max(...asked)).toBeLessThanOrEqual(3);
    expect(screen.getByText('of 200')).toBeInTheDocument();
    // Canvases are sized to the device pixel ratio.
    const canvas = container.querySelector('.ppage[data-page="1"] canvas') as HTMLCanvasElement;
    expect(canvas.width).toBe(Math.floor(W * fitWidth * CSS_UNITS * (window.devicePixelRatio || 1) + 1e-6));
    expect(doc.pages[0].render).toHaveBeenCalledOnce();
  });

  it('starts at fit width and switches to fit page and preset steps', async () => {
    serve(fakeDoc(blank(3)));
    const { container } = render(() => <PdfViewer {...props()} />);
    const label = () => container.querySelector('[data-zoom]')?.textContent;
    await vi.waitFor(() => expect(label()).toBe(`${Math.round(fitWidth * 100)}%`));
    expect(label()).toBe('121%');
    const page = container.querySelector('.ppage') as HTMLElement;
    expect(parseFloat(page.style.width)).toBeCloseTo(984, 3);
    fireEvent.click(container.querySelector('[data-action="fit-page"]')!);
    await vi.waitFor(() => expect(label()).toBe('64%'));
    fireEvent.click(container.querySelector('[data-action="zoom-in"]')!);
    await vi.waitFor(() => expect(label()).toBe('67%'));
    fireEvent.click(container.querySelector('[data-action="zoom-out"]')!);
    await vi.waitFor(() => expect(label()).toBe('50%'));
  });

  it('zooms with ctrl+wheel', async () => {
    serve(fakeDoc(blank(3)));
    const { container } = render(() => <PdfViewer {...props()} />);
    const label = () => container.querySelector('[data-zoom]')?.textContent;
    await vi.waitFor(() => expect(label()).toBe('121%'));
    const scroller = container.querySelector('.pscroll')!;
    scroller.dispatchEvent(new WheelEvent('wheel', { deltaY: 100, bubbles: true, cancelable: true }));
    expect(label()).toBe('121%');
    const ev = new WheelEvent('wheel', { deltaY: -100, ctrlKey: true, bubbles: true, cancelable: true });
    scroller.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    await vi.waitFor(() => expect(parseInt(label() ?? '0')).toBeGreaterThan(121));
  });

  it('jumps to a typed page and steps with PageDown and PageUp', async () => {
    const scrollTo = stubScroll();
    serve(fakeDoc(blank(100)));
    const { container } = render(() => <PdfViewer {...props()} />);
    await vi.waitFor(() => expect(container.querySelector('.ppage')).not.toBeNull());
    const tops = pageTops(Array.from({ length: 100 }, () => ({ w: W, h: H })), fitWidth, 20);
    const input = screen.getByLabelText('Page') as HTMLInputElement;
    expect(input.value).toBe('1');
    input.value = '50';
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(scrollTo).toHaveBeenLastCalledWith({ top: tops[49] - 8 });
    await vi.waitFor(() => expect(container.querySelector('.ppage[data-page="50"]')).not.toBeNull());
    expect(container.querySelector('.ppage[data-page="1"]')).toBeNull();
    await vi.waitFor(() => expect(input.value).toBe('50'));

    input.blur();
    fireEvent.keyDown(window, { key: 'PageDown' });
    expect(scrollTo).toHaveBeenLastCalledWith({ top: tops[50] - 8 });
    await vi.waitFor(() => expect(input.value).toBe('51'));
    fireEvent.keyDown(window, { key: 'PageUp' });
    fireEvent.keyDown(window, { key: 'PageUp' });
    expect(scrollTo).toHaveBeenLastCalledWith({ top: tops[48] - 8 });

    // Out-of-range numbers clamp to the document.
    input.value = '999';
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(scrollTo).toHaveBeenLastCalledWith({ top: tops[99] - 8 });
  });

  it('mounts the right pages after the zoom changes', async () => {
    const scrollTo = stubScroll();
    serve(fakeDoc(blank(100)));
    const { container } = render(() => <PdfViewer {...props()} />);
    const label = () => container.querySelector('[data-zoom]')?.textContent;
    await vi.waitFor(() => expect(container.querySelector('.ppage')).not.toBeNull());
    fireEvent.click(container.querySelector('[data-action="fit-page"]')!);
    await vi.waitFor(() => expect(label()).toBe('64%'));
    const z = fitZoom('page', { w: W, h: H }, { w: INITIAL_RECT.width, h: INITIAL_RECT.height });
    const tops = pageTops(Array.from({ length: 100 }, () => ({ w: W, h: H })), z, 20);
    const input = screen.getByLabelText('Page') as HTMLInputElement;
    input.value = '50';
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(scrollTo).toHaveBeenLastCalledWith({ top: tops[49] - 8 });
    await vi.waitFor(() => expect(container.querySelector('.ppage[data-page="50"]')).not.toBeNull());
    expect(container.querySelector('.ppage[data-page="1"]')).toBeNull();
    // Positions and the virtualizer agree: page 50 sits where the layout puts it.
    const p50 = container.querySelector('.ppage[data-page="50"]') as HTMLElement;
    expect(parseFloat(p50.style.top)).toBeCloseTo(tops[49], 3);
  });

  it('finds text, highlights matches and steps with Enter and Shift+Enter', async () => {
    stubScroll();
    const doc = fakeDoc([['Hello world', ' and ', 'say hello'], ['nothing here'], ['HELLO again']]);
    serve(doc);
    const { container } = render(() => <PdfViewer {...props()} />);
    await vi.waitFor(() => expect(container.querySelector('.ppage[data-page="1"] .textLayer')).not.toBeNull());
    fireEvent.click(container.querySelector('[data-action="find"]')!);
    const input = screen.getByLabelText('Find in document', { selector: 'input' }) as HTMLInputElement;
    expect(document.activeElement).toBe(input);
    input.value = 'hello';
    fireEvent.input(input);
    const count = () => container.querySelector('[data-find-count]')?.textContent;
    await vi.waitFor(() => expect(count()).toBe('1 of 3'));
    const page1 = container.querySelector('.ppage[data-page="1"]')!;
    await vi.waitFor(() => expect(page1.querySelectorAll('.hl')).toHaveLength(2));
    expect(page1.querySelector('.hl.sel')?.textContent).toBe('Hello');

    fireEvent.keyDown(input, { key: 'Enter' });
    await vi.waitFor(() => expect(count()).toBe('2 of 3'));
    await vi.waitFor(() => expect(page1.querySelector('.hl.sel')?.textContent).toBe('hello'));
    fireEvent.keyDown(input, { key: 'Enter', shiftKey: true });
    await vi.waitFor(() => expect(count()).toBe('1 of 3'));
    // Shift+Enter from the first match wraps to the last.
    fireEvent.keyDown(input, { key: 'Enter', shiftKey: true });
    await vi.waitFor(() => expect(count()).toBe('3 of 3'));
    expect(page1.querySelector('.hl.sel')).toBeNull();
    fireEvent.keyDown(input, { key: 'Enter' });
    await vi.waitFor(() => expect(count()).toBe('1 of 3'));
    // Quick presses each step once.
    fireEvent.keyDown(input, { key: 'Enter' });
    fireEvent.keyDown(input, { key: 'Enter' });
    await vi.waitFor(() => expect(count()).toBe('3 of 3'));

    // The item text is restored when the query changes.
    input.value = 'zzz';
    fireEvent.input(input);
    await vi.waitFor(() => expect(count()).toBe('No matches'));
    expect(page1.querySelectorAll('.hl')).toHaveLength(0);
    expect(page1.querySelector('.textLayer')?.textContent).toBe('Hello world and say hello');
  });

  it('inverts pages by default in the dark theme, and persists a toggle', async () => {
    let actions: ViewerAction[] = [];
    serve(fakeDoc(blank(2)));
    theme().setMode('dark');
    const { container } = render(() => <PdfViewer {...props({ setActions: (a) => (actions = a) })} />);
    await vi.waitFor(() => expect(container.querySelector('.pdfv')).not.toBeNull());
    const invert = () => actions.find((a) => a.id === 'invert');
    expect(container.querySelector('.pdfv')).toHaveClass('inv');
    expect(invert()?.active).toBe(true);
    expect(actions.map((a) => a.id)).toContain('native-pdf');

    theme().setMode('light');
    await vi.waitFor(() => expect(container.querySelector('.pdfv')).not.toHaveClass('inv'));
    expect(invert()?.active).toBe(false);

    invert()!.run();
    await vi.waitFor(() => expect(container.querySelector('.pdfv')).toHaveClass('inv'));
    expect(localStorage.getItem(INVERT_KEY)).toBe('1');
    // The saved choice wins over the theme from now on.
    theme().setMode('dark');
    theme().setMode('light');
    await Promise.resolve();
    expect(container.querySelector('.pdfv')).toHaveClass('inv');
  });

  it('opens the raw URL in a new tab for the browser viewer', async () => {
    let actions: ViewerAction[] = [];
    const open = vi.spyOn(window, 'open').mockReturnValue(null);
    onTestFinished(() => open.mockRestore());
    serve(fakeDoc(blank(1)));
    render(() => <PdfViewer {...props({ setActions: (a) => (actions = a) })} />);
    await vi.waitFor(() => expect(actions.length).toBeGreaterThan(0));
    actions.find((a) => a.id === 'native-pdf')!.run();
    expect(open).toHaveBeenCalledWith('/doc.pdf', '_blank', 'noopener');
  });

  it('asks for a password, says when it is wrong, then opens', async () => {
    let resolve!: (d: unknown) => void;
    const task: Task = { promise: new Promise((r) => (resolve = r)), onPassword: null, destroy: vi.fn() };
    h.getDocument.mockReturnValue(task);
    const { container } = render(() => <PdfViewer {...props()} />);
    await vi.waitFor(() => expect(task.onPassword).toBeTypeOf('function'));
    const update = vi.fn();
    task.onPassword!(update, 1);
    await vi.waitFor(() => expect(screen.getByRole('heading')).toHaveTextContent('doc.pdf is password protected'));
    const pw = () => screen.getByLabelText('Password') as HTMLInputElement;
    pw().value = 'nope';
    fireEvent.submit(container.querySelector('form')!);
    await vi.waitFor(() => expect(update).toHaveBeenLastCalledWith('nope'));

    task.onPassword!(update, 2);
    await vi.waitFor(() => expect(screen.getByText("That password didn't work. Try again.")).toBeInTheDocument());
    expect(pw()).toHaveAttribute('aria-invalid', 'true');
    pw().value = 'secret';
    fireEvent.submit(container.querySelector('form')!);
    await vi.waitFor(() => expect(update).toHaveBeenLastCalledWith('secret'));

    resolve(fakeDoc(blank(2)));
    await vi.waitFor(() => expect(container.querySelector('.ppage[data-page="1"]')).not.toBeNull());
    expect(container.querySelector('form')).toBeNull();
  });

  it('falls back with the reason when pdf.js cannot load the file', async () => {
    const err = Object.assign(new Error('Invalid PDF structure.'), { name: 'InvalidPDFException' });
    const task: Task = { promise: Promise.reject(err), onPassword: null, destroy: vi.fn() };
    task.promise.catch(() => {});
    h.getDocument.mockReturnValue(task);
    render(() => <PdfViewer {...props()} />);
    await vi.waitFor(() => expect(screen.getByRole('heading')).toHaveTextContent("Couldn't open doc.pdf"));
    expect(screen.getByText(/The file isn't a valid PDF\./)).toBeInTheDocument();
    expect(screen.getByText('Open raw').closest('a')).toHaveAttribute('href', '/doc.pdf');
  });

  it('shows the outline when there is one and jumps to its destinations', async () => {
    const scrollTo = stubScroll();
    const doc = fakeDoc(blank(5), [
      { title: 'Intro', dest: [0, { name: 'Fit' }], url: null, items: [] },
      { title: 'Chapter 2', dest: [{ num: 9, gen: 0 }, { name: 'XYZ' }, 0, H, null], url: null, items: [] },
    ]);
    serve(doc);
    const { container } = render(() => <PdfViewer {...props()} />);
    await vi.waitFor(() => expect(screen.getByRole('navigation', { name: 'Outline' })).toBeInTheDocument());
    fireEvent.click(screen.getByText('Chapter 2'));
    const tops = pageTops(Array.from({ length: 5 }, () => ({ w: W, h: H })), fitWidth, 20);
    await vi.waitFor(() => expect(scrollTo).toHaveBeenLastCalledWith({ top: tops[1] - 8 }));
    expect(doc.getPageIndex).toHaveBeenCalledWith({ num: 9, gen: 0 });
    // The toolbar toggle hides it.
    fireEvent.click(container.querySelector('[data-action="outline"]')!);
    await vi.waitFor(() => expect(screen.queryByRole('navigation', { name: 'Outline' })).toBeNull());
  });

  it('settles the outline open in a mid-width viewer whose scroller shrinks when it opens', async () => {
    // A 900px viewer: the scroller is 900px wide closed and 660px with the 240px sidebar open.
    const observers: { cb: () => void; el: Element | null }[] = [];
    class FakeRO {
      o: { cb: () => void; el: Element | null };
      constructor(cb: () => void) {
        this.o = { cb, el: null };
        observers.push(this.o);
      }
      observe(el: Element) {
        this.o.el = el;
      }
      unobserve() {}
      disconnect() {}
    }
    vi.stubGlobal('ResizeObserver', FakeRO);
    const width = (el: Element) => {
      if (el.classList.contains('pmain')) return 900;
      if (el.classList.contains('pscroll')) return el.parentElement?.querySelector('.poutline') ? 660 : 900;
      return 0;
    };
    const cw = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(function (this: HTMLElement) {
      return width(this);
    });
    const ch = vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockImplementation(function (this: HTMLElement) {
      return this.classList.contains('pscroll') || this.classList.contains('pmain') ? 720 : 0;
    });
    onTestFinished(() => {
      cw.mockRestore();
      ch.mockRestore();
      vi.unstubAllGlobals();
    });
    serve(fakeDoc(blank(3), [{ title: 'Intro', dest: [0, { name: 'Fit' }], url: null, items: [] }]));
    render(() => <PdfViewer {...props()} />);
    await vi.waitFor(() => expect(screen.getByRole('navigation', { name: 'Outline' })).toBeInTheDocument());
    // Every resize-observer delivery sees the size the last one left behind; the sidebar must stay put.
    for (let i = 0; i < 4; i++) {
      for (const o of observers) if (o.el?.classList.contains('pscroll')) o.cb();
      await new Promise((r) => setTimeout(r, 0));
      expect(screen.queryByRole('navigation', { name: 'Outline' })).toBeInTheDocument();
    }
  });

  it('has no outline toggle without an outline', async () => {
    serve(fakeDoc(blank(2)));
    const { container } = render(() => <PdfViewer {...props()} />);
    await vi.waitFor(() => expect(container.querySelector('.ppage')).not.toBeNull());
    await Promise.resolve();
    expect(container.querySelector('[data-action="outline"]')).toBeNull();
  });
});
