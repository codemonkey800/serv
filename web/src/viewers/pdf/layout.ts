// Page geometry for the PDF viewer: zoom levels, fit math and page offsets.

/** PDF points to CSS pixels: a page at 100% is its printed size on a 96 dpi screen. */
export const CSS_UNITS = 96 / 72;
export const MIN_ZOOM = 0.1;
export const MAX_ZOOM = 8;
/** Space between pages, in CSS px. */
export const GAP = 16;
/** The canvas backing store stops growing past this many pixels; deeper zoom gets blurrier. */
export const MAX_CANVAS_PIXELS = 16_777_216;
/** Zoom in and out walk these levels. */
export const ZOOM_LEVELS = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3, 4, 5, 6, 8];

export type FitMode = 'width' | 'page';

export interface Size {
  w: number;
  h: number;
}

export const clampZoom = (z: number) => Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, z));

/** Padding around the pages: tighter on phones. */
export const padFor = (boxW: number) => (boxW < 600 ? 8 : 20);

/**
 * The zoom that fits `page` (in PDF points) into `box` (CSS px, padding included). Fit width
 * fills the width; fit page also keeps the whole page height in view.
 */
export function fitZoom(mode: FitMode, page: Size, box: Size): number {
  const pad = padFor(box.w);
  const byW = (box.w - 2 * pad) / (page.w * CSS_UNITS);
  if (mode === 'width') return clampZoom(byW);
  const byH = (box.h - 2 * pad) / (page.h * CSS_UNITS);
  return clampZoom(Math.min(byW, byH));
}

/** The next preset level above (dir 1) or below (dir -1) `z`. */
export function stepZoom(z: number, dir: 1 | -1): number {
  const eps = 1e-3;
  if (dir > 0) return ZOOM_LEVELS.find((l) => l > z + eps) ?? MAX_ZOOM;
  for (let i = ZOOM_LEVELS.length - 1; i >= 0; i--) if (ZOOM_LEVELS[i] < z - eps) return ZOOM_LEVELS[i];
  return ZOOM_LEVELS[0];
}

/** Page size in CSS px at `zoom`. */
export const scaled = (s: Size, zoom: number): Size => ({ w: s.w * zoom * CSS_UNITS, h: s.h * zoom * CSS_UNITS });

/** Top offset of each page, plus the total height as the last element. */
export function pageTops(sizes: Size[], zoom: number, pad: number): number[] {
  const tops = new Array<number>(sizes.length + 1);
  let y = pad;
  for (let i = 0; i < sizes.length; i++) {
    tops[i] = y;
    y += sizes[i].h * zoom * CSS_UNITS + (i < sizes.length - 1 ? GAP : 0);
  }
  tops[sizes.length] = y + pad;
  return tops;
}

/** Index of the page that contains offset `y`, given `pageTops` output. */
export function pageAt(tops: number[], y: number): number {
  const n = tops.length - 1;
  if (n <= 0) return 0;
  let lo = 0;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (tops[mid] <= y) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/** Backing-store scale for a canvas of `css` size: the device pixel ratio, capped by area. */
export function outputScale(css: Size, dpr: number): number {
  const area = css.w * css.h;
  if (area <= 0) return dpr;
  return Math.max(0.5, Math.min(dpr, Math.sqrt(MAX_CANVAS_PIXELS / area)));
}
