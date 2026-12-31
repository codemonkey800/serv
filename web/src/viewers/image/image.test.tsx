import { fireEvent, render, screen } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry } from '../../api/types';
import { navigate } from '../../app/router';
import { entry, fakeLayout, press, settle } from '../../browser/testutil';
import { closeSave, openSave } from '../../save';
import ImageViewer from '.';

// The stage is 1000 × 800 and the image 4000 × 3000, so fit is 25%.
const W = 4000;
const H = 3000;

let restoreLayout: () => void;
beforeEach(() => {
  restoreLayout = fakeLayout(1000, 800);
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
    left: 0,
    top: 0,
    width: 1000,
    height: 800,
    right: 1000,
    bottom: 800,
    x: 0,
    y: 0,
    toJSON: () => ({}),
  } as DOMRect);
  vi.spyOn(HTMLImageElement.prototype, 'naturalWidth', 'get').mockReturnValue(W);
  vi.spyOn(HTMLImageElement.prototype, 'naturalHeight', 'get').mockReturnValue(H);
});
afterEach(() => {
  restoreLayout();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const img = (n: string, over: Partial<Entry> = {}) => entry('/d/', n, 'image', { mime: 'image/png', ...over });
const A = img('a.png');
const B = img('b.png');
const C = img('c.png');

function mount(opts: { siblings?: Entry[]; onEnded?: (set: (e: Entry) => void) => void; first?: Entry } = {}) {
  const [cur, setCur] = createSignal<Entry>(opts.first ?? A);
  const onEnded = vi.fn(() => opts.onEnded?.(setCur));
  const r = render(() => (
    <ImageViewer
      entry={cur()}
      src={cur().path}
      siblings={opts.siblings ?? [A, B, C]}
      onEnded={onEnded}
      setActions={() => {}}
    />
  ));
  const set = (e: Entry) => {
    setCur(e);
    flush();
  };
  return { ...r, onEnded, set };
}

const image = () => document.querySelector('img.vimg') as HTMLImageElement;
const stage = () => document.querySelector('.istage') as HTMLElement;
const zoom = () => document.querySelector('[data-zoom]')?.textContent;
const transform = () => image().style.transform;
const action = (id: string) => document.querySelector(`[data-action="${id}"]`) as HTMLButtonElement;
function load() {
  fireEvent.load(image());
  flush();
}
function translate() {
  // jsdom normalises `translate(0px, 0px)` to `translate(0px)`.
  const m = /translate\((-?[\d.e-]+)px(?:, (-?[\d.e-]+)px)?\)/.exec(transform());
  return m ? { x: Number(m[1]) + 0, y: Number(m[2] ?? 0) + 0 } : null;
}

/** Dispatches a pointer event and returns whether it was defaultPrevented. */
function ptr(type: string, x: number, y: number, init: { id?: number; type?: string } = {}): boolean {
  const e = new PointerEvent(type, {
    bubbles: true,
    cancelable: true,
    clientX: x,
    clientY: y,
    pointerId: init.id ?? 1,
    pointerType: init.type ?? 'touch',
    button: 0,
  });
  stage().dispatchEvent(e);
  flush();
  return e.defaultPrevented;
}

describe('image viewer zoom', () => {
  it('fits on load and toggles fit and actual size with 0, 1 and the toolbar', () => {
    mount();
    load();
    expect(zoom()).toBe('25%');
    expect(image()).toHaveClass('iz');
    expect(image().style.width).toBe('4000px');
    press('1');
    expect(zoom()).toBe('100%');
    press('0');
    expect(zoom()).toBe('25%');
    fireEvent.click(action('actual'));
    flush();
    expect(zoom()).toBe('100%');
    fireEvent.click(action('fit'));
    flush();
    expect(zoom()).toBe('25%');
    expect(translate()).toEqual({ x: 0, y: 0 });
  });

  it('double-click toggles fit and 100% around the point', () => {
    mount();
    load();
    // 250px right of the centre, at 25%: image point x = 1000. At 100% it stays under the cursor.
    fireEvent.dblClick(stage(), { clientX: 750, clientY: 400 });
    flush();
    expect(zoom()).toBe('100%');
    expect(translate()).toEqual({ x: -750, y: 0 });
    fireEvent.dblClick(stage(), { clientX: 100, clientY: 100 });
    flush();
    expect(zoom()).toBe('25%');
    expect(translate()).toEqual({ x: 0, y: 0 });
  });

  it('double-tap toggles too', () => {
    mount();
    load();
    ptr('pointerdown', 500, 400);
    ptr('pointerup', 500, 400);
    ptr('pointerdown', 502, 401);
    expect(ptr('pointerup', 502, 401)).toBe(true);
    expect(zoom()).toBe('100%');
  });

  it('zooms with the wheel around the cursor', () => {
    mount();
    load();
    const e = new WheelEvent('wheel', { deltaY: -100, clientX: 750, clientY: 400, bubbles: true, cancelable: true });
    stage().dispatchEvent(e);
    flush();
    expect(e.defaultPrevented).toBe(true);
    const k = Math.exp(0.2);
    expect(zoom()).toBe(`${Math.round(25 * k)}%`);
    const t = translate();
    expect(t?.x).toBeCloseTo(250 - k * 250, 3);
    expect(t?.y).toBe(0);
  });

  it('clamps + and - between 10% and 3200%', () => {
    mount();
    load();
    for (let i = 0; i < 40; i++) press('+');
    expect(zoom()).toBe('3200%');
    for (let i = 0; i < 60; i++) press('-');
    expect(zoom()).toBe('10%');
    // Below fit the image stays centred.
    expect(translate()).toEqual({ x: 0, y: 0 });
  });

  it('rotates with r and Shift+R, composing with zoom', () => {
    mount();
    load();
    press('r');
    expect(transform()).toContain('rotate(90deg)');
    // On its side the image is 3000 × 4000: fit is 20%.
    expect(zoom()).toBe('20%');
    press('1');
    expect(transform()).toContain('rotate(90deg) scale(1)');
    press('+');
    expect(transform()).toContain('rotate(90deg) scale(1.25)');
    press('R', { shiftKey: true });
    expect(transform()).toContain('rotate(0deg) scale(1.25)');
    fireEvent.click(action('rotate'));
    flush();
    expect(transform()).toContain('rotate(90deg) scale(1.25)');
  });

  it('pans by dragging only when zoomed past fit', () => {
    mount();
    load();
    ptr('pointerdown', 500, 400, { type: 'mouse' });
    ptr('pointermove', 600, 400, { type: 'mouse' });
    ptr('pointerup', 600, 400, { type: 'mouse' });
    expect(translate()).toEqual({ x: 0, y: 0 });
    press('1');
    ptr('pointerdown', 500, 400, { type: 'mouse' });
    ptr('pointermove', 600, 350, { type: 'mouse' });
    ptr('pointerup', 600, 350, { type: 'mouse' });
    expect(translate()).toEqual({ x: 100, y: -50 });
  });

  it('calls preventDefault on pointer events only while zoomed', () => {
    mount();
    load();
    expect(ptr('pointerdown', 500, 400)).toBe(false);
    expect(ptr('pointermove', 400, 400)).toBe(false);
    expect(ptr('pointerup', 400, 400)).toBe(false);
    press('+');
    expect(ptr('pointerdown', 500, 400, { id: 2 })).toBe(true);
    expect(ptr('pointermove', 400, 400, { id: 2 })).toBe(true);
    expect(ptr('pointerup', 400, 400, { id: 2 })).toBe(true);
    press('0');
    expect(ptr('pointerdown', 500, 400, { id: 3 })).toBe(false);
    expect(ptr('pointerup', 300, 400, { id: 3 })).toBe(false);
  });

  it('pinches to zoom and prevents the swipe', () => {
    mount();
    load();
    ptr('pointerdown', 400, 400, { id: 1 });
    expect(ptr('pointerdown', 600, 400, { id: 2 })).toBe(true);
    expect(ptr('pointermove', 700, 400, { id: 2 })).toBe(true);
    // Fingers 200px apart, then 300px: 1.5×.
    expect(zoom()).toBe('38%');
    expect(ptr('pointerup', 700, 400, { id: 2 })).toBe(true);
    expect(ptr('pointerup', 400, 400, { id: 1 })).toBe(true);
  });

  it('resets zoom, pan and rotation when the file changes', () => {
    const { set } = mount();
    load();
    press('1');
    press('r');
    ptr('pointerdown', 500, 400, { type: 'mouse' });
    ptr('pointermove', 550, 400, { type: 'mouse' });
    ptr('pointerup', 550, 400, { type: 'mouse' });
    set(B);
    expect(image()).toHaveAttribute('src', '/d/b.png');
    expect(image()).not.toHaveClass('iz');
    expect(transform()).toBe('');
    load();
    expect(zoom()).toBe('25%');
    expect(transform()).toContain('rotate(0deg) scale(0.25)');
    expect(translate()).toEqual({ x: 0, y: 0 });
  });

  it('keeps SVGs and GIFs in an img', () => {
    mount({ first: img('logo.svg', { mime: 'image/svg+xml' }) });
    expect(image()).toHaveAttribute('src', '/d/logo.svg');
    expect(document.querySelector('svg:not(.i):not(.glyph)')).toBeNull();
    const { set } = mount({ first: img('x.gif', { mime: 'image/gif' }) });
    set(img('y.gif', { mime: 'image/gif' }));
    expect(document.querySelectorAll('img[src="/d/y.gif"]').length).toBe(1);
  });
});

describe('image info panel', () => {
  const META = {
    width: 4032,
    height: 3024,
    exif: { Camera: 'Fujifilm X-T5', Exposure: '1/250 s · f/5.6 · ISO 160', GPS: '38.713900, -9.133400' },
  };
  const stubMeta = () => {
    const fn = vi.fn(
      async (_input: RequestInfo | URL) => new Response(JSON.stringify(META), { status: 200, headers: { 'Content-Type': 'application/json' } }),
    );
    vi.stubGlobal('fetch', fn);
    return fn;
  };

  it('loads meta lazily, once per file, and links GPS to OpenStreetMap', async () => {
    const fetchFn = stubMeta();
    const { set } = mount();
    load();
    await settle();
    expect(fetchFn).not.toHaveBeenCalled();
    press('i');
    await settle();
    expect(fetchFn).toHaveBeenCalledTimes(1);
    expect(String(fetchFn.mock.calls[0][0])).toBe('/__serv/api/meta?path=/d/a.png');
    const panel = screen.getByRole('complementary', { name: 'Photo details' });
    expect(panel).toHaveTextContent('Fujifilm X-T5');
    expect(panel).toHaveTextContent('4032 × 3024 · 12.2 MP');
    const link = screen.getByRole('link', { name: '38.7139° N, 9.1334° W' });
    expect(link.getAttribute('href')).toBe(
      'https://www.openstreetmap.org/?mlat=38.7139&mlon=-9.1334#map=15/38.7139/-9.1334',
    );
    expect(action('info')).toHaveAttribute('aria-pressed', 'true');

    press('i');
    expect(screen.queryByRole('complementary')).toBeNull();
    fireEvent.click(action('info'));
    await settle();
    expect(screen.getByRole('complementary')).toHaveTextContent('Fujifilm X-T5');
    expect(fetchFn).toHaveBeenCalledTimes(1);

    // A new file fetches its own, once.
    set(B);
    await settle();
    expect(fetchFn).toHaveBeenCalledTimes(2);
    set(A);
    await settle();
    expect(fetchFn).toHaveBeenCalledTimes(2);
  });

  it('shows the loaded size without fetching for zip entries', async () => {
    const fetchFn = stubMeta();
    const [cur] = createSignal(img('in.png'));
    render(() => (
      <ImageViewer
        entry={cur()}
        src="/__serv/zip/entry?path=%2Fa.zip&entry=in.png"
        siblings={[cur()]}
        onEnded={() => {}}
        setActions={() => {}}
      />
    ));
    load();
    press('i');
    await settle();
    expect(fetchFn).not.toHaveBeenCalled();
    expect(screen.getByRole('complementary')).toHaveTextContent('4000 × 3000');
  });
});

describe('image slideshow', () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
  });

  function start(seconds: number) {
    fireEvent.click(action('slideshow'));
    flush();
    fireEvent.click(document.querySelector(`[data-interval="${seconds}"]`) as Element);
    flush();
  }

  it('offers 3, 5 and 10 s and advances by calling onEnded', () => {
    const { onEnded } = mount({ onEnded: () => {} });
    fireEvent.click(action('slideshow'));
    flush();
    expect(screen.getAllByRole('menuitem').map((m) => m.textContent)).toEqual(['Every 3 s', 'Every 5 s', 'Every 10 s']);
    fireEvent.click(screen.getByRole('menuitem', { name: 'Every 3 s' }));
    flush();
    expect(action('slideshow')).toHaveAttribute('aria-pressed', 'true');
    expect(action('slideshow')).toHaveTextContent('Playing · 3 s');
    vi.advanceTimersByTime(2999);
    expect(onEnded).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onEnded).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(3000);
    expect(onEnded).toHaveBeenCalledTimes(2);
  });

  it('keeps going through images the slideshow stepped to', () => {
    const order = [A, B, C];
    let i = 0;
    const { onEnded } = mount({
      onEnded: (set) => {
        i = (i + 1) % order.length;
        set(order[i]);
      },
    });
    start(5);
    vi.advanceTimersByTime(5000);
    flush();
    expect(image()).toHaveAttribute('src', '/d/b.png');
    vi.advanceTimersByTime(5000);
    flush();
    expect(image()).toHaveAttribute('src', '/d/c.png');
    expect(onEnded).toHaveBeenCalledTimes(2);
    expect(action('slideshow')).toHaveAttribute('aria-pressed', 'true');
  });

  it('holds still while a save is open, and goes on after it', () => {
    const { onEnded } = mount();
    start(3);
    openSave({ items: [], download: () => {} });
    flush();
    vi.advanceTimersByTime(10_000);
    expect(onEnded).not.toHaveBeenCalled();
    expect(action('slideshow')).toHaveAttribute('aria-pressed', 'true');
    closeSave();
    flush();
    vi.advanceTimersByTime(3000);
    expect(onEnded).toHaveBeenCalledTimes(1);
  });

  it('pauses and resumes with Space, keeping the time left', () => {
    const { onEnded } = mount();
    start(10);
    vi.advanceTimersByTime(4000);
    press(' ');
    expect(action('slideshow')).toHaveTextContent('Paused · 10 s');
    vi.advanceTimersByTime(60_000);
    expect(onEnded).not.toHaveBeenCalled();
    press(' ');
    vi.advanceTimersByTime(5999);
    expect(onEnded).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onEnded).toHaveBeenCalledTimes(1);
  });

  it('stops on Esc without closing anything else', () => {
    const { onEnded } = mount();
    start(3);
    press('Escape');
    expect(action('slideshow')).toHaveAttribute('aria-pressed', 'false');
    expect(action('slideshow')).toHaveAttribute('aria-label', 'Start slideshow');
    vi.advanceTimersByTime(10_000);
    expect(onEnded).not.toHaveBeenCalled();
  });

  it('stops when the user navigates', () => {
    const { onEnded, set } = mount();
    start(3);
    vi.advanceTimersByTime(1000);
    set(C);
    expect(action('slideshow')).toHaveAttribute('aria-pressed', 'false');
    vi.advanceTimersByTime(10_000);
    expect(onEnded).not.toHaveBeenCalled();
  });

  it('stops on the toolbar button', () => {
    const { onEnded } = mount();
    start(3);
    fireEvent.click(action('slideshow'));
    flush();
    expect(action('slideshow')).toHaveAttribute('aria-pressed', 'false');
    vi.advanceTimersByTime(10_000);
    expect(onEnded).not.toHaveBeenCalled();
  });

  it('skips files that are not images to reach the next image', () => {
    navigate('/d/a.png?view');
    const doc = entry('/d/', 'notes.txt', 'text');
    const { onEnded, set } = mount({ siblings: [A, doc, B] });
    start(3);
    vi.advanceTimersByTime(3000);
    flush();
    expect(onEnded).not.toHaveBeenCalled();
    expect(location.pathname + location.search).toBe('/d/b.png?view');
    // The frame shows B and the slideshow keeps going. A is the frame's next file (wrapping), so
    // that step goes through onEnded.
    set(B);
    expect(action('slideshow')).toHaveAttribute('aria-pressed', 'true');
    vi.advanceTimersByTime(3000);
    flush();
    expect(onEnded).toHaveBeenCalledOnce();
  });

  it('is disabled without another image to show', () => {
    mount({ siblings: [A, entry('/d/', 'notes.txt', 'text')] });
    expect(action('slideshow')).toBeDisabled();
  });
});
