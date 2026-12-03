import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal, flush, onCleanup, onSettled, untrack, type Accessor } from 'solid-js';
import { observeElementRect } from '@tanstack/virtual-core';
import { TextLayer, type PDFPageProxy } from 'pdfjs-dist';
import type { TextContent } from 'pdfjs-dist/types/src/display/api';
import { Icon, KindIcon } from '../../lib/icons';
import { useShortcut } from '../../lib/keys';
import { createVirtualizer } from '../../lib/virtual';
import Fallback from '../fallback';
import { IconZoomIn, IconZoomOut } from '../image/icons';
import { wheelFactor } from '../image/zoom';
import type { ViewerProps } from '../types';
import { findIn, firstFrom, itemRanges, normalizeQuery, pageText, stepMatch, type Match, type PageText, type TextItemLike } from './find';
import { IconContrast, IconFitPage, IconFitWidth, IconSidebar, IconWindow } from './icons';
import { inverted, setInverted } from './invert';
import {
  clampZoom,
  CSS_UNITS,
  fitZoom,
  GAP,
  outputScale,
  padFor,
  pageAt,
  pageTops,
  stepZoom,
  type FitMode,
  type Size,
} from './layout';
import { failureReason, openPdf, resolveDest, type PDFDocumentProxy } from './pdf';
import './pdf.css';

/** Layout size before the scroller has been measured (and in tests, which have no layout). */
export const INITIAL_RECT = { width: 1024, height: 720 };
/** Re-rendering canvases after a zoom waits for the zoom to settle. */
const RERENDER_MS = 120;
const FIND_DEBOUNCE_MS = 150;

type Phase =
  | { kind: 'loading' }
  | { kind: 'password'; wrong: boolean }
  | { kind: 'error'; reason: string }
  | { kind: 'ready'; doc: PDFDocumentProxy; base: Size };

/**
 * PDF viewer built on pdf.js: pages render to canvases only near the viewport, with a text
 * layer for selection, zoom, page navigation, an outline, find, and inverted pages for dark mode.
 */
export default function PdfViewer(props: ViewerProps) {
  return (
    <Show when={props.src} keyed>
      {(src: string) => <PdfDoc {...props} src={src} />}
    </Show>
  );
}

function PdfDoc(props: ViewerProps) {
  const src = untrack(() => props.src);
  const [phase, setPhase] = createSignal<Phase>({ kind: 'loading' }, { ownedWrite: true });
  let answer: ((pw: string | null) => void) | null = null;

  const openNative = () => window.open(src, '_blank', 'noopener');
  const invertIcon = <IconContrast />;
  const nativeIcon = <IconWindow />;
  createEffect(
    () => ({ on: inverted(), set: props.setActions }),
    ({ on, set }) => {
      set([
        { id: 'invert', label: 'Invert pages', icon: invertIcon, active: on, run: () => setInverted(!inverted()) },
        { id: 'native-pdf', label: 'Open in browser viewer', icon: nativeIcon, run: openNative },
      ]);
    },
  );

  onSettled(() => {
    let alive = true;
    const opened = openPdf(
      src,
      (wrong) =>
        new Promise((resolve) => {
          answer = resolve;
          setPhase({ kind: 'password', wrong });
        }),
    );
    opened.promise
      .then(async (doc) => {
        const first = await doc.getPage(1);
        const vp = first.getViewport({ scale: 1 });
        if (alive) setPhase({ kind: 'ready', doc, base: { w: vp.width, h: vp.height } });
      })
      .catch((e: unknown) => {
        if (alive) setPhase({ kind: 'error', reason: failureReason(e) });
      });
    return () => {
      alive = false;
      answer = null;
      opened.destroy();
    };
  });

  const submitPassword = (e: SubmitEvent) => {
    e.preventDefault();
    const input = (e.currentTarget as HTMLFormElement).elements.namedItem('password') as HTMLInputElement | null;
    const pw = input?.value ?? '';
    if (!pw || !answer) return;
    const a = answer;
    answer = null;
    setPhase({ kind: 'loading' });
    a(pw);
  };

  return (
    <>
      <Show when={phase().kind === 'loading'}>
        <div class="vload" aria-busy="true" data-viewer="pdf" />
      </Show>
      <Show when={phase().kind === 'error' && (phase() as { reason: string }).reason}>
        {(reason) => (
          <Fallback {...props} reason={`Couldn't open ${props.entry.name}`} detail={`${reason()} Try the browser's own viewer.`} />
        )}
      </Show>
      <Show when={phase().kind === 'password' && phase()} keyed>
        {(p: Phase) => (
          <div class="unsup" data-viewer="pdf">
            <form class="ucard ppw" onSubmit={submitPassword} data-password>
              <KindIcon kind="pdf" class="xl big" />
              <h2>{props.entry.name} is password protected</h2>
              <p>{(p as { wrong: boolean }).wrong ? "That password didn't work. Try again." : 'Enter its password to open it.'}</p>
              <div class="btns">
                <input
                  class="inp"
                  type="password"
                  name="password"
                  autocomplete="off"
                  aria-label="Password"
                  aria-invalid={(p as { wrong: boolean }).wrong ? 'true' : undefined}
                  ref={(el) => queueMicrotask(() => el.focus())}
                />
                <button class="btn pri" type="submit">
                  <Icon name="lock" />
                  Open
                </button>
                <button class="btn" type="button" onClick={openNative}>
                  Open in browser viewer
                </button>
              </div>
            </form>
          </div>
        )}
      </Show>
      <Show when={phase().kind === 'ready' && phase()} keyed>
        {(p: Phase) => {
          const r = p as Extract<Phase, { kind: 'ready' }>;
          return <Reader doc={r.doc} base={r.base} name={props.entry.name} />;
        }}
      </Show>
    </>
  );
}

interface OutlineItem {
  title: string;
  dest: string | unknown[] | null;
  url: string | null;
  items: OutlineItem[];
}

/** A highlighted part of one text item: `k` is the match's index in the match list. */
interface Seg {
  item: number;
  from: number;
  to: number;
  k: number;
}

interface PageCtx {
  doc: PDFDocumentProxy;
  zoom: Accessor<number>;
  page: (i: number) => Promise<PDFPageProxy>;
  text: (i: number) => Promise<TextContent>;
  noteSize: (i: number, s: Size) => void;
  segs: (i: number) => Seg[] | undefined;
  sel: Accessor<number>;
  /** The match whose highlight should be scrolled into view once it renders. */
  pending: () => number;
  reveal: (el: HTMLElement) => void;
}

function Reader(props: { doc: PDFDocumentProxy; base: Size; name: string }) {
  const doc = props.doc;
  const base = props.base;
  const n = doc.numPages;
  let scroller: HTMLDivElement | undefined;
  let pageInput: HTMLInputElement | undefined;
  let findInput: HTMLInputElement | undefined;

  // ---- page sizes: page 1's until a page has been loaded ----
  const sizes: Size[] = Array.from({ length: n }, () => base);
  const [sizesV, setSizesV] = createSignal(0, { ownedWrite: true });
  let bumpQueued = false;
  const noteSize = (i: number, s: Size) => {
    const c = sizes[i];
    if (Math.abs(c.w - s.w) < 0.5 && Math.abs(c.h - s.h) < 0.5) return;
    sizes[i] = s;
    if (bumpQueued) return;
    bumpQueued = true;
    queueMicrotask(() => {
      bumpQueued = false;
      setSizesV((x) => x + 1);
    });
  };

  const pages = new Map<number, Promise<PDFPageProxy>>();
  const page = (i: number) => {
    let p = pages.get(i);
    if (!p) {
      p = doc.getPage(i + 1);
      pages.set(i, p);
    }
    return p;
  };
  const texts = new Map<number, Promise<TextContent>>();
  const text = (i: number) => {
    let t = texts.get(i);
    if (!t) {
      t = page(i).then((pg) => pg.getTextContent());
      texts.set(i, t);
    }
    return t;
  };

  // ---- zoom ----
  const [box, setBox] = createSignal<Size>({ w: INITIAL_RECT.width, h: INITIAL_RECT.height }, { ownedWrite: true });
  const [fit, setFit] = createSignal<FitMode | null>('width', { ownedWrite: true });
  const [custom, setCustom] = createSignal(1, { ownedWrite: true });
  const zoomFor = (f: FitMode | null, c: number, b: Size) => (f ? fitZoom(f, base, b) : clampZoom(c));
  const zoom = createMemo(() => zoomFor(fit(), custom(), box()));
  const pad = createMemo(() => padFor(box().w));
  const tops = createMemo(() => {
    sizesV();
    return pageTops(sizes, zoom(), pad());
  });
  const width = createMemo(() => {
    sizesV();
    let m = 0;
    for (const s of sizes) m = Math.max(m, s.w);
    return m * zoom() * CSS_UNITS + 2 * pad();
  });

  /**
   * Changes the zoom (and/or the box) and keeps the point at (ax, ay), relative to the scroller,
   * over the same spot of the same page.
   */
  const rezoom = (next: { fit?: FitMode | null; custom?: number; box?: Size }, ax?: number, ay = 0) => {
    const f = next.fit !== undefined ? next.fit : fit();
    const c = next.custom ?? custom();
    const b = next.box ?? box();
    const z0 = zoom();
    const z1 = zoomFor(f, c, b);
    const el = scroller;
    let target: { top: number; left: number } | null = null;
    if (el && Math.abs(z1 - z0) > 1e-6) {
      const t0 = tops();
      const y = el.scrollTop + ay;
      const p = pageAt(t0, y);
      const h0 = sizes[p].h * z0 * CSS_UNITS || 1;
      const frac = Math.max(0, (y - t0[p]) / h0);
      const t1 = pageTops(sizes, z1, padFor(b.w));
      const x = ax ?? el.clientWidth / 2;
      const left = ((el.scrollLeft + x) * z1) / z0 - x;
      target = { top: t1[p] + frac * sizes[p].h * z1 * CSS_UNITS - ay, left: Math.max(0, left) };
    }
    if (next.fit !== undefined) setFit(next.fit);
    if (next.custom !== undefined) setCustom(clampZoom(next.custom));
    if (next.box) setBox(next.box);
    if (target && el) {
      flush();
      el.scrollTo?.({ top: Math.max(0, target.top), left: target.left });
    }
  };
  const zoomStep = (dir: 1 | -1) => rezoom({ fit: null, custom: stepZoom(zoom(), dir) });
  const setFitMode = (f: FitMode) => rezoom({ fit: f });

  // ---- current page and jumps ----
  const [current, setCurrentSignal] = createSignal(0, { ownedWrite: true });
  // Mirrors `current` for handlers: a signal read right after its write still has the old value.
  let cur = 0;
  const setCurrent = (i: number) => {
    cur = i;
    setCurrentSignal(i);
  };
  const pageFromScroll = () => {
    const el = scroller;
    if (!el) return;
    const t = tops();
    const atEnd = el.scrollHeight > el.clientHeight && el.scrollTop + el.clientHeight >= el.scrollHeight - 2;
    setCurrent(atEnd ? n - 1 : pageAt(t, el.scrollTop + el.clientHeight / 3));
  };
  /** Scrolls page `i` (0-based) to the top, `offset` px into it. */
  const goTo = (i: number, offset = 0) => {
    const k = Math.max(0, Math.min(n - 1, i));
    const top = Math.max(0, tops()[k] - Math.min(pad(), GAP / 2) + offset);
    scroller?.scrollTo?.({ top });
    setCurrent(k);
  };

  /** Jumps to the typed page. A blur only jumps when the number was changed. */
  const commitPage = (force: boolean) => {
    const raw = pageInput?.value.trim() ?? '';
    if (!force && raw === String(cur + 1)) return;
    const want = Number.parseInt(raw, 10);
    if (Number.isFinite(want)) goTo(want - 1);
    if (pageInput) pageInput.value = String(cur + 1);
  };

  // ---- virtualizer ----
  // Options are built untracked: this runs in the component body and inside the wrapper's effect
  // compute, where a tracked read would never re-run. The effect below pushes zoom, padding and
  // size changes instead.
  const v = createVirtualizer(() =>
    untrack(() => ({
      count: n,
      getScrollElement: () => scroller ?? null,
      estimateSize: (i: number) => sizes[i].h * untrack(zoom) * CSS_UNITS,
      gap: GAP,
      paddingStart: pad(),
      paddingEnd: pad(),
      overscan: 1,
      initialRect: INITIAL_RECT,
      // A hidden or not-yet-laid-out scroller reports 0 height; keep the last real size instead.
      observeElementRect: (inst, cb) =>
        observeElementRect(inst, (r) => {
          if (r.height) cb(r);
        }),
    })),
  );
  createEffect(
    () => [zoom(), pad(), sizesV()] as const,
    ([, p]) => {
      const vz = v.virtualizer;
      vz.setOptions({ ...vz.options, paddingStart: p, paddingEnd: p });
      // Drops cached sizes so estimateSize is asked again, and republishes the rows.
      vz.measure();
    },
  );

  // ---- outline ----
  const [outline, setOutline] = createSignal<OutlineItem[] | null>(null, { ownedWrite: true });
  const [side, setSide] = createSignal<boolean | null>(null, { ownedWrite: true });
  const sideOpen = () => !!outline()?.length && !!side();
  /**
   * The viewer's width without the sidebar. The scroller's own width shrinks by 240px when the
   * sidebar opens beside it, so deciding on that would close it again and loop.
   */
  const viewW = () => scroller?.parentElement?.clientWidth || box().w;
  const openDest = (item: OutlineItem) => {
    resolveDest(doc, item.dest).then(
      (t) => {
        if (!t) return;
        const s = sizes[t.page] ?? base;
        const off = t.top != null ? Math.max(0, s.h - t.top) * zoom() * CSS_UNITS : 0;
        goTo(t.page, off);
        if (viewW() < 760) setSide(false);
      },
      () => {},
    );
  };

  // ---- find ----
  const [findOpen, setFindOpen] = createSignal(false, { ownedWrite: true });
  const [query, setQuery] = createSignal('', { ownedWrite: true });
  const [matches, setMatches] = createSignal<Match[]>([], { ownedWrite: true });
  const [sel, setSelSignal] = createSignal(-1, { ownedWrite: true });
  // Mirrors `sel` for handlers, like `cur`.
  let selIdx = -1;
  const setSel = (k: number) => {
    selIdx = k;
    setSelSignal(k);
  };
  const [searching, setSearching] = createSignal(false, { ownedWrite: true });
  const pageTexts = new Map<number, PageText>();
  const textOf = async (i: number) => {
    let t = pageTexts.get(i);
    if (!t) {
      t = pageText((await text(i)).items as TextItemLike[]);
      pageTexts.set(i, t);
    }
    return t;
  };
  let pending = -1;
  let list: Match[] = [];

  const select = (k: number) => {
    const m = list[k];
    if (!m) return;
    pending = k;
    setSel(k);
    // A page that isn't mounted is scrolled to; its highlight then reveals the match.
    if (!v.items().some((it) => it.index === m.page)) goTo(m.page);
  };
  const stepFind = (dir: 1 | -1) => select(stepMatch(selIdx, list.length, dir));

  createEffect(
    () => normalizeQuery(query()),
    (q) => {
      list = [];
      pending = -1;
      setMatches([]);
      setSel(-1);
      if (!q) return;
      let stale = false;
      const timer = setTimeout(async () => {
        setSearching(true);
        const from = cur;
        let chosen = false;
        try {
          for (let i = 0; i < n; i++) {
            const found = findIn(await textOf(i), q, i);
            if (stale) return;
            if (found.length) list = [...list, ...found];
            const last = i === n - 1;
            if (found.length || last) setMatches(list);
            // Start at the first match on or after the page in view, unless the user already stepped.
            if (selIdx >= 0) chosen = true;
            if (!chosen && list.length && (last || list[list.length - 1].page >= from)) {
              chosen = true;
              select(firstFrom(list, from));
            }
          }
        } catch {
          // A page whose text can't be read ends the search with what was found.
        } finally {
          if (!stale) setSearching(false);
        }
      }, FIND_DEBOUNCE_MS);
      return () => {
        stale = true;
        clearTimeout(timer);
      };
    },
  );

  const segsByPage = createMemo(() => {
    const map = new Map<number, Seg[]>();
    matches().forEach((m, k) => {
      const t = pageTexts.get(m.page);
      if (!t) return;
      let arr = map.get(m.page);
      if (!arr) map.set(m.page, (arr = []));
      for (const r of itemRanges(t, m.start, m.end)) arr.push({ ...r, k });
    });
    return map;
  });

  const openFind = () => {
    setFindOpen(true);
    flush();
    findInput?.focus();
    findInput?.select();
  };
  const closeFind = () => {
    setFindOpen(false);
    setQuery('');
  };
  const onFindKey = (e: KeyboardEvent) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      stepFind(e.shiftKey ? -1 : 1);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeFind();
    }
  };

  /** Scrolls the scroller so `el` sits a third of the way down, unless it's already well in view. */
  const reveal = (el: HTMLElement) => {
    pending = -1;
    const s = scroller;
    if (!s) return;
    const r = el.getBoundingClientRect();
    const b = s.getBoundingClientRect();
    const inView = r.top >= b.top + 24 && r.bottom <= b.bottom - 24 && r.left >= b.left && r.right <= b.right;
    if (inView && b.height > 0) return;
    s.scrollTo?.({
      top: Math.max(0, s.scrollTop + r.top - b.top - b.height / 3),
      left: Math.max(0, s.scrollLeft + r.left - b.left - b.width / 2),
    });
  };

  // ---- keys ----
  useShortcut('PageDown', () => goTo(cur + 1), { scope: 'viewer' });
  useShortcut('PageUp', () => goTo(cur - 1), { scope: 'viewer' });
  useShortcut('+', () => zoomStep(1), { scope: 'viewer' });
  useShortcut('=', () => zoomStep(1), { scope: 'viewer' });
  useShortcut('-', () => zoomStep(-1), { scope: 'viewer' });
  useShortcut('0', () => setFitMode('width'), { scope: 'viewer' });
  useShortcut('mod+f', openFind, { scope: 'viewer', inInput: true });

  // ---- scroller: wheel zoom, resize, swipe guard ----
  const onWheel = (e: WheelEvent) => {
    if (!(e.ctrlKey || e.metaKey)) return;
    e.preventDefault();
    const r = scroller?.getBoundingClientRect();
    // A trackpad pinch arrives as ctrl+wheel with small pixel deltas.
    const pinch = e.ctrlKey && e.deltaMode === 0 && Math.abs(e.deltaY) < 50;
    rezoom(
      { fit: null, custom: zoom() * wheelFactor(e.deltaY, e.deltaMode, pinch) },
      r ? e.clientX - r.left : undefined,
      r ? e.clientY - r.top : 0,
    );
  };
  /** Horizontal touch drags pan a zoomed page instead of swiping to the next file. */
  const guardSwipe = (e: PointerEvent) => {
    const el = scroller;
    if (e.pointerType === 'touch' && el && el.scrollWidth > el.clientWidth + 1) e.preventDefault();
  };
  let ro: ResizeObserver | undefined;
  const measure = () => {
    const el = scroller;
    if (!el || !el.clientWidth || !el.clientHeight) return;
    const b = box();
    if (b.w === el.clientWidth && b.h === el.clientHeight) return;
    rezoom({ box: { w: el.clientWidth, h: el.clientHeight } });
  };
  const scrollerRef = (el: HTMLDivElement) => {
    scroller = el;
    el.addEventListener('wheel', onWheel, { passive: false });
    if (typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(measure);
      ro.observe(el);
    }
  };
  onSettled(() => {
    // rezoom flushes, which onSettled doesn't allow; measure just after it instead.
    queueMicrotask(measure);
    doc.getOutline().then(
      (o) => {
        setOutline(o && o.length ? (o as OutlineItem[]) : null);
        // Decided once, so a resize the sidebar itself causes can't flip it.
        if (side() === null) setSide(viewW() >= 760);
      },
      () => {},
    );
  });
  onCleanup(() => {
    scroller?.removeEventListener('wheel', onWheel);
    ro?.disconnect();
  });

  const ctx: PageCtx = {
    doc,
    zoom,
    page,
    text,
    noteSize,
    segs: (i) => segsByPage().get(i),
    sel,
    pending: () => pending,
    reveal,
  };

  const countLabel = () => {
    const m = matches().length;
    if (!m) return searching() ? 'Searching…' : query().trim() ? 'No matches' : '';
    return `${sel() + 1} of ${m}${searching() ? '+' : ''}`;
  };

  return (
    <div class={{ pdfv: true, inv: inverted() }} data-viewer="pdf">
      <div class="dtool" role="toolbar" aria-label="PDF tools">
        <Show when={outline()?.length}>
          <button
            class="ibtn"
            aria-label="Outline"
            title="Outline"
            aria-pressed={sideOpen() ? 'true' : 'false'}
            data-action="outline"
            onClick={() => setSide(!sideOpen())}
          >
            <IconSidebar />
          </button>
        </Show>
        <button class="ibtn" aria-label="Previous page" title="Previous page (PageUp)" onClick={() => goTo(cur - 1)}>
          <Icon name="chl" />
        </button>
        <input
          class="inp pnum"
          name="page"
          inputmode="numeric"
          aria-label="Page"
          value={String(current() + 1)}
          ref={(el) => (pageInput = el)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              commitPage(true);
            }
          }}
          onBlur={() => commitPage(false)}
        />
        <span class="meta" data-pages>
          of {n}
        </span>
        <button class="ibtn" aria-label="Next page" title="Next page (PageDown)" onClick={() => goTo(cur + 1)}>
          <Icon name="chr" />
        </button>
        <span class="sp" />
        <button class="ibtn" aria-label="Zoom out" title="Zoom out (-)" data-action="zoom-out" onClick={() => zoomStep(-1)}>
          <IconZoomOut />
        </button>
        <span class="meta zl" data-zoom>
          {Math.round(zoom() * 100)}%
        </span>
        <button class="ibtn" aria-label="Zoom in" title="Zoom in (+)" data-action="zoom-in" onClick={() => zoomStep(1)}>
          <IconZoomIn />
        </button>
        <button
          class="ibtn"
          aria-label="Fit width"
          title="Fit width (0)"
          aria-pressed={fit() === 'width' ? 'true' : 'false'}
          data-action="fit-width"
          onClick={() => setFitMode('width')}
        >
          <IconFitWidth />
        </button>
        <button
          class="ibtn"
          aria-label="Fit page"
          title="Fit page"
          aria-pressed={fit() === 'page' ? 'true' : 'false'}
          data-action="fit-page"
          onClick={() => setFitMode('page')}
        >
          <IconFitPage />
        </button>
        <button
          class="ibtn"
          aria-label="Find in document"
          title="Find (Ctrl+F)"
          aria-pressed={findOpen() ? 'true' : 'false'}
          data-action="find"
          onClick={() => (findOpen() ? closeFind() : openFind())}
        >
          <Icon name="search" />
        </button>
      </div>
      <Show when={findOpen()}>
        <div class="pfind" role="search">
          <input
            class="inp"
            type="search"
            name="find"
            placeholder="Find in document"
            aria-label="Find in document"
            ref={(el) => (findInput = el)}
            value={query()}
            onInput={(e) => setQuery(e.currentTarget.value)}
            onKeyDown={onFindKey}
          />
          <span class="meta" aria-live="polite" data-find-count>
            {countLabel()}
          </span>
          <button class="ibtn" aria-label="Previous match" title="Previous (Shift+Enter)" disabled={!matches().length} onClick={() => stepFind(-1)}>
            <Icon name="chl" />
          </button>
          <button class="ibtn" aria-label="Next match" title="Next (Enter)" disabled={!matches().length} onClick={() => stepFind(1)}>
            <Icon name="chr" />
          </button>
          <button class="ibtn" aria-label="Close find" title="Close (Esc)" onClick={closeFind}>
            <Icon name="close" />
          </button>
        </div>
      </Show>
      <div class="pmain">
        <Show when={sideOpen()}>
          <nav class="poutline" aria-label="Outline">
            <OutlineList items={outline() ?? []} open={openDest} />
          </nav>
        </Show>
        <div
          class="pscroll"
          role="region"
          aria-label={`${props.name}, pages`}
          tabindex={0}
          ref={scrollerRef}
          onScroll={pageFromScroll}
          onPointerDown={guardSwipe}
          onPointerMove={guardSwipe}
          onPointerUp={guardSwipe}
        >
          <div class="prows" style={{ height: `${tops()[n]}px`, width: `${width()}px` }}>
            <For each={v.items()} keyed={(it) => it.index}>
              {(it) => <Page index={it().index} top={tops()[it().index]} ctx={ctx} size={(sizesV(), sizes[it().index])} />}
            </For>
          </div>
        </div>
      </div>
    </div>
  );
}

function OutlineList(props: { items: OutlineItem[]; open: (i: OutlineItem) => void }) {
  return (
    <ul>
      <For each={props.items}>
        {(item) => (
          <li>
            <Show
              when={item.url}
              fallback={
                <button type="button" title={item.title} onClick={() => props.open(item)}>
                  {item.title}
                </button>
              }
            >
              {(url) => (
                <a href={url()} target="_blank" rel="noopener noreferrer" title={item.title}>
                  {item.title}
                </a>
              )}
            </Show>
            <Show when={item.items?.length}>
              <OutlineList items={item.items} open={props.open} />
            </Show>
          </li>
        )}
      </For>
    </ul>
  );
}

/** One page: a canvas at the device pixel ratio, re-rendered after zooms, and a text layer. */
function Page(props: { index: number; top: number; size: Size; ctx: PageCtx }) {
  const ctx = props.ctx;
  const i = untrack(() => props.index);
  let host: HTMLDivElement | undefined;
  const [layer, setLayer] = createSignal<{ divs: HTMLElement[]; strs: string[] } | null>(null, { ownedWrite: true });

  // Canvas: rendered on mount, and again once a zoom settles. Until then the old one stretches.
  let rendered = false;
  createEffect(
    () => ctx.zoom(),
    (zoom) => {
      let cancelled = false;
      let task: { cancel: () => void; promise: Promise<unknown> } | undefined;
      const run = async () => {
        const pg = await ctx.page(i);
        if (cancelled || !host) return;
        const base = pg.getViewport({ scale: 1 });
        ctx.noteSize(i, { w: base.width, h: base.height });
        const vp = pg.getViewport({ scale: zoom * CSS_UNITS });
        const out = outputScale({ w: vp.width, h: vp.height }, globalThis.devicePixelRatio || 1);
        const canvas = document.createElement('canvas');
        // The epsilon keeps float noise (983.9999…) from losing a pixel.
        canvas.width = Math.max(1, Math.floor(vp.width * out + 1e-6));
        canvas.height = Math.max(1, Math.floor(vp.height * out + 1e-6));
        canvas.setAttribute('aria-hidden', 'true');
        task = pg.render({ canvas, viewport: vp, transform: out !== 1 ? [out, 0, 0, out, 0, 0] : undefined });
        try {
          await task.promise;
        } catch {
          // cancelled by a newer zoom or by unmounting; a page that fails to draw stays blank
          return;
        }
        if (cancelled || !host) return;
        const old = host.querySelector('canvas');
        if (old) old.replaceWith(canvas);
        else host.prepend(canvas);
        rendered = true;
      };
      const timer = setTimeout(() => void run(), rendered ? RERENDER_MS : 0);
      return () => {
        cancelled = true;
        clearTimeout(timer);
        task?.cancel();
      };
    },
  );

  // Text layer: built once at the mount zoom. Its positions are percentages and its font sizes
  // follow --total-scale-factor, so later zooms only change that variable.
  onSettled(() => {
    let tl: TextLayer | undefined;
    let cancelled = false;
    void (async () => {
      try {
        const [pg, tc] = await Promise.all([ctx.page(i), ctx.text(i)]);
        if (cancelled || !host) return;
        const div = document.createElement('div');
        div.className = 'textLayer';
        tl = new TextLayer({ textContentSource: tc, container: div, viewport: pg.getViewport({ scale: untrack(ctx.zoom) * CSS_UNITS }) });
        await tl.render();
        if (cancelled || !host) return;
        host.append(div);
        setLayer({ divs: tl.textDivs, strs: tl.textContentItemsStr });
      } catch {
        // no text layer: the page still shows, it just can't be selected or searched visually
      }
    })();
    return () => {
      cancelled = true;
      tl?.cancel();
    };
  });

  // Find highlights: wrap matched ranges of the text divs in spans.
  let touched: number[] = [];
  createEffect(
    () => ({ l: layer(), segs: ctx.segs(i), sel: ctx.sel() }),
    ({ l, segs, sel }) => {
      if (!l) return;
      for (const d of touched) if (l.divs[d]) l.divs[d].textContent = l.strs[d];
      touched = [];
      if (!segs?.length) return;
      const byItem = new Map<number, Seg[]>();
      for (const s of segs) {
        let arr = byItem.get(s.item);
        if (!arr) byItem.set(s.item, (arr = []));
        arr.push(s);
      }
      let selEl: HTMLElement | null = null;
      for (const [item, parts] of byItem) {
        const div = l.divs[item];
        const str = l.strs[item];
        if (!div || str == null) continue;
        parts.sort((a, b) => a.from - b.from);
        const frag = document.createDocumentFragment();
        let at = 0;
        for (const p of parts) {
          if (p.from > at) frag.append(str.slice(at, p.from));
          const mark = document.createElement('span');
          mark.className = p.k === sel ? 'hl sel' : 'hl';
          mark.textContent = str.slice(Math.max(at, p.from), p.to);
          frag.append(mark);
          if (p.k === sel && !selEl) selEl = mark;
          at = Math.max(at, p.to);
        }
        if (at < str.length) frag.append(str.slice(at));
        div.replaceChildren(frag);
        touched.push(item);
      }
      if (selEl && ctx.pending() === sel) ctx.reveal(selEl);
    },
  );

  const css = () => ({ w: props.size.w * ctx.zoom() * CSS_UNITS, h: props.size.h * ctx.zoom() * CSS_UNITS });
  return (
    <div
      class="ppage"
      data-page={i + 1}
      data-index={i}
      ref={(el) => (host = el)}
      style={{
        top: `${props.top}px`,
        width: `${css().w}px`,
        height: `${css().h}px`,
        'margin-left': `${-css().w / 2}px`,
        '--total-scale-factor': String(ctx.zoom() * CSS_UNITS),
      }}
    />
  );
}
