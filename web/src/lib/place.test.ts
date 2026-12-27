import { describe, expect, it } from 'vitest';
import { placeAt, placeBy, placeSubmenu } from './place';

const view = { w: 800, h: 600 };
const size = { w: 200, h: 300 };
const rect = (left: number, top: number, w = 40, h = 30) => ({ left, top, right: left + w, bottom: top + h });

describe('placeAt', () => {
  it('opens right of and below the point', () => {
    expect(placeAt({ x: 100, y: 50 }, size, view)).toEqual({ left: 100, top: 50 });
  });
  it('flips left at the right edge', () => {
    expect(placeAt({ x: 700, y: 50 }, size, view)).toEqual({ left: 500, top: 50 });
  });
  it('opens upwards at the bottom edge', () => {
    expect(placeAt({ x: 100, y: 500 }, size, view)).toEqual({ left: 100, top: 200 });
  });
  it('does both in a corner, and keeps the margin', () => {
    expect(placeAt({ x: 800, y: 600 }, size, view)).toEqual({ left: 592, top: 292 });
    expect(placeAt({ x: 0, y: 0 }, size, view)).toEqual({ left: 8, top: 8 });
  });
  it('starts a menu taller than the viewport at the margin', () => {
    expect(placeAt({ x: 100, y: 400 }, { w: 200, h: 900 }, view)).toEqual({ left: 100, top: 8 });
  });
  it('takes another margin', () => {
    expect(placeAt({ x: 0, y: 0 }, size, view, 20)).toEqual({ left: 20, top: 20 });
  });
});

describe('placeBy', () => {
  it('opens below the anchor with right edges aligned', () => {
    expect(placeBy(rect(500, 100), size, view)).toEqual({ left: 340, top: 130 });
  });
  it('stays inside the right edge', () => {
    expect(placeBy(rect(780, 100), size, view)).toEqual({ left: 592, top: 130 });
  });
  it('opens above the anchor when there is no room below', () => {
    expect(placeBy(rect(500, 500), size, view)).toEqual({ left: 340, top: 200 });
  });
  it('stays on screen in a corner', () => {
    expect(placeBy(rect(0, 570), size, view)).toEqual({ left: 8, top: 270 });
    expect(placeBy(rect(0, 0), size, view)).toEqual({ left: 8, top: 30 });
  });
  it('starts a menu taller than the viewport at the margin, beside the anchor', () => {
    expect(placeBy(rect(500, 300), { w: 200, h: 900 }, view)).toEqual({ left: 300, top: 8 });
  });
  it('goes left of an anchor with no room below or above, so the anchor stays uncovered', () => {
    expect(placeBy(rect(750, 300), { w: 200, h: 400 }, view)).toEqual({ left: 550, top: 192 });
  });
  it('goes right of it when only that side has room', () => {
    expect(placeBy(rect(20, 300), { w: 200, h: 400 }, view)).toEqual({ left: 60, top: 192 });
  });
  it('covers an anchor that leaves no side, such as a whole row', () => {
    expect(placeBy(rect(0, 300, 800), { w: 200, h: 400 }, view)).toEqual({ left: 592, top: 192 });
  });
});

describe('placeSubmenu', () => {
  const sub = { w: 180, h: 120 };
  it('opens to the right, level with the item', () => {
    expect(placeSubmenu(rect(100, 80, 220), sub, view)).toEqual({ left: 320, top: 80, side: 'right' });
  });
  it('opens to the left when only that side has room', () => {
    expect(placeSubmenu(rect(560, 80, 220), sub, view)).toEqual({ left: 380, top: 80, side: 'left' });
  });
  it('moves up at the bottom edge', () => {
    expect(placeSubmenu(rect(100, 560, 220), sub, view)).toEqual({ left: 320, top: 472, side: 'right' });
  });
  it('stays on screen in a corner', () => {
    expect(placeSubmenu(rect(580, 570, 220), sub, view)).toEqual({ left: 400, top: 472, side: 'left' });
  });
  it('starts a menu taller than the viewport at the margin', () => {
    expect(placeSubmenu(rect(100, 300, 220), { w: 180, h: 900 }, view)).toEqual({ left: 320, top: 8, side: 'right' });
  });
  it('takes the wider side when neither has room, clamped', () => {
    expect(placeSubmenu(rect(40, 80, 220), sub, { w: 320, h: 600 })).toEqual({ left: 132, top: 80, side: 'right' });
    expect(placeSubmenu(rect(60, 80, 220), sub, { w: 320, h: 600 })).toEqual({ left: 8, top: 80, side: 'left' });
  });
});
