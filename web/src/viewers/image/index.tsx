import { For, Show } from '@solidjs/web';
import { createEffect, createSignal, onCleanup, runWithOwner } from 'solid-js';
import { meta as fetchMeta } from '../../api/client';
import type { Entry } from '../../api/types';
import { isServUrl } from '../../app/prefix';
import { entry as zipEntryParam, navigate, path, viewUrl } from '../../app/router';
import { isAbort } from '../../api/error';
import { useShortcut } from '../../lib/keys';
import { toast } from '../../lib/toast';
import { saving } from '../../save';
import Fallback from '../fallback';
import type { ViewerProps } from '../types';
import { IconFit, IconInfo, IconPause, IconRotate, IconSlides, IconZoomIn, IconZoomOut } from './icons';
import { InfoPanel, type MetaState } from './info';
import { createSlideshow, INTERVALS } from './slideshow';
import {
  clampPan,
  fitScale,
  rotateView,
  transformOf,
  wheelFactor,
  ZOOM_STEP,
  zoomAt,
  type Size,
  type View,
} from './zoom';
import './image.css';

/** HEIC and HEIF: no browser engine decodes them reliably, so they go straight to the fallback. */
export function isHeif(name: string, mime: string): boolean {
  return /\.(heic|heif)$/i.test(name) || /^image\/hei[cf]/i.test(mime);
}

/** Two taps closer than this, in ms and px, are a double tap. */
const DOUBLE_TAP_MS = 300;
const DOUBLE_TAP_PX = 30;
/** A touch that travels further than this, in px, is a drag, not a tap. */
const TAP_SLOP = 10;
const EPS = 1e-6;

/**
 * Image viewer: fit, zoom, pan and rotate, a details panel, and a slideshow. SVGs load through
 * `<img>` too, never inline, so their scripts can't run. GIFs animate as `<img>` does.
 */
export default function ImageViewer(props: ViewerProps) {
  return (
    <Show
      when={!isHeif(props.entry.name, props.entry.mime)}
      fallback={
        <Fallback
          {...props}
          reason={`${props.entry.name} can't be shown in this browser`}
          detail="Browsers can't decode HEIC images yet. Download the file to open it in Photos, Preview, or another app."
        />
      }
    >
      <ZoomImage {...props} />
    </Show>
  );
}

interface Snapshot {
  v: View;
  /** Natural size, once the image has loaded. */
  natural: Size | null;
  zoomed: boolean;
}

function ZoomImage(props: ViewerProps) {
  let stage: HTMLDivElement | undefined;
  let bar: HTMLElement | undefined;

  // ---- view state: plain values for the handlers, one signal for rendering ----
  let natural: Size | null = null;
  let v: View = { scale: 1, x: 0, y: 0, rot: 0 };
  // Whether the view tracks the fit scale, so a resize or rotation refits.
  let fitted = true;
  const [snap, setSnap] = createSignal<Snapshot>({ v, natural, zoomed: false }, { ownedWrite: true });
  const [dragging, setDragging] = createSignal(false, { ownedWrite: true });

  const measure = (): { box: Size; full: Size } => {
    if (!stage) return { box: { w: 0, h: 0 }, full: { w: 0, h: 0 } };
    const cs = getComputedStyle(stage);
    const px = (parseFloat(cs.paddingLeft) || 0) + (parseFloat(cs.paddingRight) || 0);
    const py = (parseFloat(cs.paddingTop) || 0) + (parseFloat(cs.paddingBottom) || 0);
    const full = { w: stage.clientWidth, h: stage.clientHeight };
    return { full, box: { w: Math.max(0, full.w - px), h: Math.max(0, full.h - py) } };
  };
  const fitFor = (rot: number) => (natural ? fitScale(natural, measure().box, rot) : 1);
  const isZoomed = () => natural !== null && v.scale > fitFor(v.rot) + EPS;

  const commit = () => setSnap({ v: { ...v }, natural, zoomed: isZoomed() });

  /** Sets the view, centring it at or below fit and keeping a zoomed image over the stage. */
  const apply = (next: View) => {
    if (!natural) return;
    const fit = fitFor(next.rot);
    v = next.scale <= fit + EPS ? { ...next, x: 0, y: 0 } : clampPan(next, natural, measure().full);
    fitted = Math.abs(v.scale - fit) < EPS;
    commit();
  };
  const fit = () => {
    v = { ...v, scale: fitFor(v.rot), x: 0, y: 0 };
    fitted = true;
    commit();
  };
  const zoomBy = (f: number, px = 0, py = 0) => apply(zoomAt(v, v.scale * f, px, py));
  const actual = () => apply(zoomAt(v, 1, 0, 0));
  /** Double-click or double-tap: fit goes to 100% around the point, anything else back to fit. */
  const toggle = (px: number, py: number) => {
    if (!natural) return;
    if (Math.abs(v.scale - fitFor(v.rot)) < EPS) apply(zoomAt(v, 1, px, py));
    else fit();
  };
  const rotate = (quarters: number) => {
    v = rotateView(v, quarters);
    if (fitted) fit();
    else apply(v);
  };

  // Each file starts at fit, unrotated.
  createEffect(
    () => props.src,
    () => {
      natural = null;
      v = { scale: 1, x: 0, y: 0, rot: 0 };
      fitted = true;
      pts.clear();
      pan = null;
      pinch = null;
      setDragging(false);
      commit();
    },
  );

  const onLoad = (e: Event) => {
    const img = e.currentTarget as HTMLImageElement;
    const { box } = measure();
    // An SVG without a size reports 0: treat it as filling the stage.
    natural = { w: img.naturalWidth || box.w || 300, h: img.naturalHeight || box.h || 150 };
    fit();
  };

  // ---- pointer: pan, pinch, double tap ----
  const pts = new Map<number, { x: number; y: number }>();
  let pan: { id: number; x: number; y: number } | null = null;
  let pinch: { d: number; mx: number; my: number } | null = null;
  // A pinch happened since the first finger went down: every event until all lift is ours.
  let gestured = false;
  let tap: { id: number; x: number; y: number; moved: boolean } | null = null;
  let lastTap: { t: number; x: number; y: number } | null = null;
  let lastTouchToggle = 0;

  /** Pointer position relative to the stage centre. */
  const local = (e: { clientX: number; clientY: number }) => {
    const r = stage?.getBoundingClientRect();
    if (!r) return { x: 0, y: 0 };
    return { x: e.clientX - r.left - r.width / 2, y: e.clientY - r.top - r.height / 2 };
  };
  const two = () => {
    const [a, b] = [...pts.values()];
    return { d: Math.hypot(a.x - b.x, a.y - b.y) || 1, mx: (a.x + b.x) / 2, my: (a.y + b.y) / 2 };
  };

  const onDown = (e: PointerEvent) => {
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    const p = local(e);
    pts.set(e.pointerId, p);
    if (pts.size === 1) {
      gestured = false;
      tap = { id: e.pointerId, x: p.x, y: p.y, moved: false };
    } else tap = null;
    if (pts.size >= 2) {
      pinch = two();
      pan = null;
      gestured = true;
      setDragging(false);
      e.preventDefault();
      return;
    }
    if (isZoomed()) {
      e.preventDefault();
      pan = { id: e.pointerId, x: p.x, y: p.y };
      setDragging(true);
      try {
        stage?.setPointerCapture(e.pointerId);
      } catch {
        // capture is a nicety: a pan still works while the pointer stays over the stage
      }
    }
  };

  const onMove = (e: PointerEvent) => {
    if (!pts.has(e.pointerId)) return;
    const p = local(e);
    pts.set(e.pointerId, p);
    if (tap && tap.id === e.pointerId && Math.hypot(p.x - tap.x, p.y - tap.y) > TAP_SLOP) tap.moved = true;
    if (pinch && pts.size >= 2) {
      const prev = pinch;
      const now = two();
      pinch = now;
      // Scale around the fingers' midpoint, then follow the midpoint as it moves.
      const z = zoomAt(v, v.scale * (now.d / prev.d), now.mx, now.my);
      apply({ ...z, x: z.x + now.mx - prev.mx, y: z.y + now.my - prev.my });
      e.preventDefault();
      return;
    }
    if (gestured) {
      e.preventDefault();
      return;
    }
    if (pan && pan.id === e.pointerId) {
      apply({ ...v, x: v.x + p.x - pan.x, y: v.y + p.y - pan.y });
      pan.x = p.x;
      pan.y = p.y;
      e.preventDefault();
    } else if (isZoomed()) e.preventDefault();
  };

  const end = (e: PointerEvent, cancelled: boolean) => {
    if (!pts.has(e.pointerId)) return;
    const p = local(e);
    pts.delete(e.pointerId);
    const wasPan = pan?.id === e.pointerId;
    if (wasPan) {
      pan = null;
      setDragging(false);
    }
    if (pinch) {
      if (pts.size < 2) pinch = null;
      e.preventDefault();
      return;
    }
    if (gestured || wasPan || isZoomed()) e.preventDefault();
    const t = tap;
    tap = null;
    if (cancelled || gestured || e.pointerType !== 'touch' || !t || t.id !== e.pointerId || t.moved) return;
    const now = Date.now();
    if (lastTap && now - lastTap.t < DOUBLE_TAP_MS && Math.hypot(p.x - lastTap.x, p.y - lastTap.y) < DOUBLE_TAP_PX) {
      lastTap = null;
      lastTouchToggle = now;
      toggle(p.x, p.y);
      e.preventDefault();
    } else lastTap = { t: now, x: p.x, y: p.y };
  };

  const onDblClick = (e: MouseEvent) => {
    // A double tap already toggled; some browsers send a dblclick after it.
    if (Date.now() - lastTouchToggle < 600) return;
    const p = local(e);
    toggle(p.x, p.y);
  };

  const onWheel = (e: WheelEvent) => {
    if (!natural) return;
    e.preventDefault();
    const p = local(e);
    zoomBy(wheelFactor(e.deltaY, e.deltaMode, e.ctrlKey), p.x, p.y);
  };

  let ro: ResizeObserver | undefined;
  const stageRef = (el: HTMLDivElement) => {
    stage = el;
    // Wheel listeners must be non-passive to stop the page zooming or scrolling.
    el.addEventListener('wheel', onWheel, { passive: false });
    if (typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(() => {
        if (!natural) return;
        if (fitted) fit();
        else apply(v);
      });
      ro.observe(el);
    }
  };
  onCleanup(() => {
    stage?.removeEventListener('wheel', onWheel);
    ro?.disconnect();
  });

  // ---- details panel ----
  const [info, setInfo] = createSignal(false, { ownedWrite: true });
  const [meta, setMeta] = createSignal<{ src: string; st: MetaState } | null>(null, { ownedWrite: true });
  const metaCache = new Map<string, MetaState>();
  createEffect(
    () => (info() ? { src: props.src, path: props.entry.path } : null),
    (req) => {
      if (!req) return;
      const { src, path } = req;
      const hit = metaCache.get(src);
      if (hit) {
        setMeta({ src, st: hit });
        return;
      }
      // Zip entries and other /__serv/ sources have no meta route.
      if (isServUrl(src)) {
        metaCache.set(src, { status: 'none' });
        setMeta({ src, st: { status: 'none' } });
        return;
      }
      const ctrl = new AbortController();
      setMeta({ src, st: { status: 'loading' } });
      fetchMeta(path, ctrl.signal).then(
        (data) => {
          const st: MetaState = { status: 'ok', data };
          metaCache.set(src, st);
          if (!ctrl.signal.aborted) setMeta({ src, st });
        },
        (err) => {
          if (isAbort(err) || ctrl.signal.aborted) return;
          // Not cached: opening the panel again retries.
          setMeta({ src, st: { status: 'error' } });
        },
      );
      return () => ctrl.abort();
    },
  );
  const metaNow = () => {
    const m = meta();
    return m && m.src === props.src ? m.st : null;
  };

  // ---- slideshow ----
  let expectNav = false;
  const imageSiblings = () => props.siblings.filter((e) => e.kind === 'image').length;
  const slides = createSlideshow(() => {
    if (saving()) return;
    const sibs = props.siblings;
    const n = sibs.length;
    const i = sibs.findIndex((e) => e.path === props.entry.path);
    // The next image after this one, wrapping and skipping files of other kinds.
    let target: Entry | undefined;
    for (let k = 1; k < n; k++) {
      const e = sibs[(i + k) % n];
      if (e.kind === 'image' && e.path !== props.entry.path) {
        target = e;
        break;
      }
    }
    if (!target) {
      slides.stop();
      toast('Slideshow stopped', { timeout: 2500 });
      return;
    }
    expectNav = true;
    // The frame's onEnded steps one sibling. When that sibling is the target, let the frame step
    // (it may be filtering to same-type); otherwise jump past the non-images directly.
    if (sibs[(i + 1) % n].path === target.path) props.onEnded();
    else navigate(zipEntryParam() != null ? viewUrl(path(), target.path) : viewUrl(target.path));
  });
  onCleanup(() => slides.stop());
  // A new file the slideshow didn't ask for means the user navigated: stop.
  createEffect(
    () => props.entry.path,
    () => {
      if (!slides.isPlaying()) return;
      if (expectNav) {
        expectNav = false;
        slides.restart();
      } else slides.stop();
    },
  );

  const [menu, setMenu] = createSignal(false, { ownedWrite: true });
  let pop: HTMLDivElement | undefined;
  const startShow = (s: number) => {
    setMenu(false);
    expectNav = false;
    slides.start(s);
  };
  const onShowButton = () => {
    if (slides.isPlaying()) slides.stop();
    else setMenu(!menu());
  };
  createEffect(menu, (open) => {
    if (!open) return;
    const away = (e: PointerEvent) => {
      if (!(e.target instanceof Node) || !pop?.contains(e.target)) setMenu(false);
    };
    document.addEventListener('pointerdown', away, true);
    return () => document.removeEventListener('pointerdown', away, true);
  });

  // Progress bar: one animation per slide, paused with the show.
  let anim: Animation | undefined;
  let animFor: { el: HTMLElement; epoch: number } | undefined;
  createEffect(slides.state, (s) => {
    if (!s || !bar || typeof bar.animate !== 'function') return;
    if (!animFor || animFor.el !== bar || animFor.epoch !== s.epoch) {
      anim?.cancel();
      anim = bar.animate([{ width: '0%' }, { width: '100%' }], { duration: s.seconds * 1000, fill: 'forwards' });
      animFor = { el: bar, epoch: s.epoch };
    }
    if (s.paused) anim?.pause();
    else anim?.play();
  });

  // ---- keys ----
  useShortcut('+', () => zoomBy(ZOOM_STEP), { scope: 'viewer' });
  useShortcut('=', () => zoomBy(ZOOM_STEP), { scope: 'viewer' });
  useShortcut('-', () => zoomBy(1 / ZOOM_STEP), { scope: 'viewer' });
  useShortcut('0', fit, { scope: 'viewer' });
  useShortcut('1', actual, { scope: 'viewer' });
  useShortcut('r', () => rotate(1), { scope: 'viewer' });
  useShortcut('shift+r', () => rotate(-1), { scope: 'viewer' });
  useShortcut('i', () => setInfo(!info()), { scope: 'viewer' });
  // Space and Esc belong to the slideshow (and its menu) only while it's up. Registered later,
  // they win over the frame's Esc, which closes the viewer.
  createEffect(
    () => slides.state() !== null || menu(),
    (on) => {
      if (!on) return;
      const offs = runWithOwner(null, () => [
        useShortcut(' ', () => slides.togglePause(), { scope: 'viewer' }),
        useShortcut(
          'Escape',
          () => {
            if (menu()) setMenu(false);
            else slides.stop();
          },
          { scope: 'viewer' },
        ),
      ]);
      return () => offs?.forEach((off) => off());
    },
  );

  const imgStyle = () => {
    const { natural: n, v: cur } = snap();
    if (!n) return undefined;
    return {
      width: `${n.w}px`,
      height: `${n.h}px`,
      'margin-left': `${-n.w / 2}px`,
      'margin-top': `${-n.h / 2}px`,
      transform: transformOf(cur),
    };
  };
  const showLabel = () => {
    const s = slides.state();
    if (!s) return 'Slideshow';
    return `${s.paused ? 'Paused' : 'Playing'} · ${s.seconds} s`;
  };

  return (
    <div class="ivw" data-viewer="image">
      <div class="iwrap">
        <div
          class={['istage', { zoomed: snap().zoomed, drag: dragging() }]}
          ref={stageRef}
          onPointerDown={onDown}
          onPointerMove={onMove}
          onPointerUp={(e) => end(e, false)}
          onPointerCancel={(e) => end(e, true)}
          onDblClick={onDblClick}
        >
          <img
            class={['vimg', { iz: !!snap().natural, px: snap().v.scale >= 4 }]}
            src={props.src}
            alt={props.entry.name}
            decoding="async"
            draggable={false}
            style={imgStyle()}
            onLoad={onLoad}
          />
        </div>
        <Show when={slides.state()}>
          <div class="slideprog" aria-hidden="true">
            <i ref={(el) => (bar = el)} />
          </div>
        </Show>
        <div class="pill" role="toolbar" aria-label="Image tools">
          <button class="ibtn" aria-label="Zoom out" title="Zoom out (-)" data-action="zoom-out" onClick={() => zoomBy(1 / ZOOM_STEP)}>
            <IconZoomOut />
          </button>
          <span class="zl" data-zoom>
            {Math.round(snap().v.scale * 100)}%
          </span>
          <button class="ibtn" aria-label="Zoom in" title="Zoom in (+)" data-action="zoom-in" onClick={() => zoomBy(ZOOM_STEP)}>
            <IconZoomIn />
          </button>
          <button class="ibtn" aria-label="Fit to screen" title="Fit (0)" data-action="fit" onClick={fit}>
            <IconFit />
          </button>
          <button class="ibtn lbl" aria-label="Actual size" title="Actual size (1)" data-action="actual" onClick={actual}>
            1:1
          </button>
          <span class="vs" />
          <button class="ibtn" aria-label="Rotate 90°" title="Rotate (r, Shift+R back)" data-action="rotate" onClick={() => rotate(1)}>
            <IconRotate />
          </button>
          <button
            class="ibtn"
            aria-pressed={info() ? 'true' : 'false'}
            aria-label="Photo info"
            title="Info (i)"
            data-action="info"
            onClick={() => setInfo(!info())}
          >
            <IconInfo />
          </button>
          <span class="vs" />
          <div class="pop" ref={(el) => (pop = el)}>
            <button
              class="ibtn lbl"
              aria-pressed={slides.state() ? 'true' : 'false'}
              aria-label={slides.state() ? 'Stop slideshow' : 'Start slideshow'}
              aria-haspopup={slides.state() ? undefined : 'menu'}
              aria-expanded={slides.state() ? undefined : menu() ? 'true' : 'false'}
              title={slides.state() ? 'Stop slideshow (Esc). Space pauses.' : 'Slideshow'}
              disabled={!slides.state() && imageSiblings() < 2}
              data-action="slideshow"
              onClick={onShowButton}
            >
              {slides.state() ? <IconPause /> : <IconSlides />}
              <span class="hide-sm">{showLabel()}</span>
            </button>
            <Show when={menu()}>
              <div class="menu" role="menu" aria-label="Slideshow interval">
                <For each={INTERVALS}>
                  {(s) => (
                    <button class="mi" role="menuitem" data-interval={s} onClick={() => startShow(s)}>
                      Every {s} s
                    </button>
                  )}
                </For>
              </div>
            </Show>
          </div>
        </div>
      </div>
      <Show when={info()}>
        <InfoPanel entry={props.entry} natural={snap().natural} meta={metaNow()} icon={<IconInfo />} onClose={() => setInfo(false)} />
      </Show>
    </div>
  );
}
