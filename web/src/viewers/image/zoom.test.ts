import { describe, expect, it } from 'vitest';
import {
  clampPan,
  clampZoom,
  fitScale,
  MAX_ZOOM,
  MIN_ZOOM,
  rotateView,
  toStage,
  transformOf,
  wheelFactor,
  zoomAt,
  type View,
} from './zoom';

const close = (a: { x: number; y: number }, b: { x: number; y: number }) => {
  expect(a.x).toBeCloseTo(b.x, 6);
  expect(a.y).toBeCloseTo(b.y, 6);
};

/** The image point under stage point p, by inverting `toStage`. */
function underPoint(v: View, px: number, py: number) {
  const a = (-v.rot * Math.PI) / 180;
  const dx = (px - v.x) / v.scale;
  const dy = (py - v.y) / v.scale;
  return { x: dx * Math.cos(a) - dy * Math.sin(a), y: dx * Math.sin(a) + dy * Math.cos(a) };
}

describe('zoom math', () => {
  it('keeps the image point under the cursor still', () => {
    const v: View = { scale: 0.5, x: 40, y: -20, rot: 0 };
    const q = underPoint(v, 120, 80);
    const z = zoomAt(v, 2, 120, 80);
    expect(z.scale).toBe(2);
    close(toStage(z, q.x, q.y), { x: 120, y: 80 });
  });

  it('keeps the point still when the image is rotated', () => {
    for (const rot of [90, 180, 270, -90]) {
      const v: View = { scale: 1.5, x: -30, y: 12, rot };
      const q = underPoint(v, -200, 150);
      const z = zoomAt(v, 0.4, -200, 150);
      close(toStage(z, q.x, q.y), { x: -200, y: 150 });
      expect(z.rot).toBe(rot);
    }
  });

  it('clamps zoom to 10%..3200%', () => {
    expect(clampZoom(0.01)).toBe(MIN_ZOOM);
    expect(clampZoom(100)).toBe(MAX_ZOOM);
    expect(clampZoom(2)).toBe(2);
    const v: View = { scale: 1, x: 0, y: 0, rot: 0 };
    expect(zoomAt(v, 1000, 10, 10).scale).toBe(32);
    expect(zoomAt(v, 0.001, 10, 10).scale).toBe(0.1);
  });

  it('fits the rotated box, never above 100%', () => {
    const img = { w: 4000, h: 3000 };
    const box = { w: 1000, h: 800 };
    expect(fitScale(img, box, 0)).toBe(0.25);
    // On its side the image is 3000 wide and 4000 tall.
    expect(fitScale(img, box, 90)).toBe(0.2);
    expect(fitScale(img, box, -90)).toBe(0.2);
    expect(fitScale(img, box, 180)).toBe(0.25);
    expect(fitScale({ w: 64, h: 64 }, box, 0)).toBe(1);
    expect(fitScale({ w: 0, h: 0 }, box, 0)).toBe(1);
  });

  it('rotation composes with zoom in the transform', () => {
    let v: View = { scale: 2, x: 10, y: 0, rot: 0 };
    v = rotateView(v, 1);
    expect(v).toEqual({ scale: 2, x: 0, y: 10, rot: 90 });
    expect(transformOf(v)).toBe('translate(0px, 10px) rotate(90deg) scale(2)');
    v = rotateView(zoomAt(v, 4, 0, 0), -1);
    expect(transformOf(v)).toBe('translate(20px, 0px) rotate(0deg) scale(4)');
    // An image corner lands where rotation and scale together put it.
    const r = { scale: 2, x: 0, y: 0, rot: 90 };
    close(toStage(r, 100, 0), { x: 0, y: 200 });
  });

  it('keeps a zoomed image over the stage when panning', () => {
    const img = { w: 1000, h: 1000 };
    const stage = { w: 500, h: 500 };
    expect(clampPan({ scale: 1, x: 900, y: -900, rot: 0 }, img, stage)).toEqual({ scale: 1, x: 250, y: -250, rot: 0 });
    // Smaller than the stage on an axis: centred there.
    expect(clampPan({ scale: 0.4, x: 50, y: 50, rot: 0 }, img, stage)).toEqual({ scale: 0.4, x: 0, y: 0, rot: 0 });
  });

  it('turns wheel deltas into zoom factors', () => {
    expect(wheelFactor(-100, 0, false)).toBeGreaterThan(1);
    expect(wheelFactor(100, 0, false)).toBeLessThan(1);
    expect(wheelFactor(-3, 1, false)).toBeCloseTo(wheelFactor(-48, 0, false));
    // Pinch deltas are small, so they zoom faster per unit.
    expect(wheelFactor(-10, 0, true)).toBeGreaterThan(wheelFactor(-10, 0, false));
  });
});
