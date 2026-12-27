// Where a menu goes, as pure math over viewport coordinates: the caller measures, these decide.

export interface Point {
  x: number;
  y: number;
}
export interface Size {
  w: number;
  h: number;
}
export interface Rect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}
export interface Placed {
  left: number;
  top: number;
}

/** Keeps a span of `size` inside `0..view`. One that can't fit starts at the margin. */
const clamp = (at: number, size: number, view: number, margin: number) =>
  Math.max(margin, Math.min(at, view - margin - size));

/** A menu at a pointer: right of and below it, flipping left or upwards when it would overflow. */
export function placeAt(point: Point, size: Size, view: Size, margin = 8): Placed {
  const left = point.x + size.w > view.w - margin ? point.x - size.w : point.x;
  const top = point.y + size.h > view.h - margin ? point.y - size.h : point.y;
  return { left: clamp(left, size.w, view.w, margin), top: clamp(top, size.h, view.h, margin) };
}

/**
 * A menu on a button: below it with right edges aligned, above it when there is no room below. With
 * room for neither, beside it, so the button stays in reach to close the menu again. An anchor as
 * wide as the view (a row) has no side, and is covered.
 */
export function placeBy(anchor: Rect, size: Size, view: Size, margin = 8): Placed {
  const below = anchor.bottom + size.h <= view.h - margin;
  const above = anchor.top - size.h >= margin;
  let left = anchor.right - size.w;
  if (!below && !above) {
    if (anchor.left - size.w >= margin) left = anchor.left - size.w;
    else if (anchor.right + size.w <= view.w - margin) left = anchor.right;
  }
  const top = below ? anchor.bottom : above ? anchor.top - size.h : anchor.top;
  return { left: clamp(left, size.w, view.w, margin), top: clamp(top, size.h, view.h, margin) };
}

/** A submenu beside its parent item, on the side with room, its top at the item's top. */
export function placeSubmenu(item: Rect, size: Size, view: Size, margin = 8): Placed & { side: 'right' | 'left' } {
  const roomRight = view.w - margin - item.right;
  const roomLeft = item.left - margin;
  // With room on neither side, the wider one overlaps the parent least.
  const side = size.w <= roomRight || (size.w > roomLeft && roomRight >= roomLeft) ? 'right' : 'left';
  const left = side === 'right' ? item.right : item.left - size.w;
  return { left: clamp(left, size.w, view.w, margin), top: clamp(item.top, size.h, view.h, margin), side };
}
