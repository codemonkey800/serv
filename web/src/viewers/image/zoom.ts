// Zoom, pan and rotation math for the image viewer. Pure, so it's tested on its own.
//
// The image is laid out at its natural size with its centre on the stage's centre, then moved
// with `translate(x, y) rotate(rot) scale(scale)` around its centre. An image point q (relative
// to the image centre, in natural pixels) lands at `(x, y) + R(rot) · scale · q` on the stage,
// relative to the stage centre.

export const MIN_ZOOM = 0.1;
export const MAX_ZOOM = 32;
/** Factor for one `+` or `-` press, or a toolbar zoom button. */
export const ZOOM_STEP = 1.25;

export interface View {
  scale: number;
  /** Offset of the image centre from the stage centre, in stage px. */
  x: number;
  y: number;
  /** Clockwise degrees, a multiple of 90. Not normalised. */
  rot: number;
}

export interface Size {
  w: number;
  h: number;
}

export const clampZoom = (s: number) => Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, s));

/** Whether a rotation turns the image on its side. */
export const sideways = (rot: number) => ((((rot / 90) % 2) + 2) % 2) === 1;

/** The image's on-screen box at scale 1, after rotation. */
export function rotatedSize(img: Size, rot: number): Size {
  return sideways(rot) ? { w: img.h, h: img.w } : img;
}

/**
 * The scale that fits the rotated image inside `box`. Never above 100%, so small images aren't
 * blown up, and never below the minimum zoom.
 */
export function fitScale(img: Size, box: Size, rot: number): number {
  const r = rotatedSize(img, rot);
  if (r.w <= 0 || r.h <= 0 || box.w <= 0 || box.h <= 0) return 1;
  return clampZoom(Math.min(box.w / r.w, box.h / r.h, 1));
}

/** Where image point `q` lands on the stage under view `v`, relative to the stage centre. */
export function toStage(v: View, qx: number, qy: number): { x: number; y: number } {
  const a = (v.rot * Math.PI) / 180;
  const cos = Math.cos(a);
  const sin = Math.sin(a);
  return {
    x: v.x + v.scale * (qx * cos - qy * sin),
    y: v.y + v.scale * (qx * sin + qy * cos),
  };
}

/**
 * Zooms to `next` (clamped) keeping the image point under stage point (px, py) still. Rotation
 * doesn't change the math: the point's offset from the image centre just scales.
 */
export function zoomAt(v: View, next: number, px: number, py: number): View {
  const scale = clampZoom(next);
  const k = scale / v.scale;
  return { ...v, scale, x: px - k * (px - v.x), y: py - k * (py - v.y) };
}

/** Rotates by `quarters` quarter turns (positive is clockwise) around the stage centre. */
export function rotateView(v: View, quarters: number): View {
  const q = ((quarters % 4) + 4) % 4;
  let { x, y } = v;
  for (let i = 0; i < q; i++) [x, y] = [-y, x];
  return { ...v, x: x + 0, y: y + 0, rot: v.rot + 90 * quarters };
}

/**
 * Keeps the image covering the stage while it's bigger than the stage, and centred on any axis
 * where it's smaller.
 */
export function clampPan(v: View, img: Size, stage: Size): View {
  const r = rotatedSize(img, v.rot);
  const mx = Math.max(0, (r.w * v.scale - stage.w) / 2);
  const my = Math.max(0, (r.h * v.scale - stage.h) / 2);
  return { ...v, x: Math.min(mx, Math.max(-mx, v.x)) + 0, y: Math.min(my, Math.max(-my, v.y)) + 0 };
}

/** The CSS transform for a view. Rotation and scale compose around the image centre. */
export function transformOf(v: View): string {
  return `translate(${v.x}px, ${v.y}px) rotate(${v.rot}deg) scale(${v.scale})`;
}

/** Wheel delta to a zoom factor. Trackpad pinch arrives as a ctrl+wheel with small deltas. */
export function wheelFactor(deltaY: number, deltaMode: number, pinch: boolean): number {
  const px = deltaMode === 1 ? deltaY * 16 : deltaMode === 2 ? deltaY * 400 : deltaY;
  const d = Math.max(-100, Math.min(100, px));
  return Math.exp(-d * (pinch ? 0.01 : 0.002));
}
