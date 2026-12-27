// What is selected in the browsed folder. Two ideas: the cursor is the one entry the keyboard is on,
// and the picked set holds the entries chosen by a multi-select input. The selection is the picked
// set when it isn't empty, else the cursor entry, unless a toggle took that entry out or a
// multi-selection was cleared: then nothing is selected and the cursor only marks the place.
import { createSignal } from 'solid-js';

const norm = (d: string) => (d.endsWith('/') ? d : d + '/');

/** The folder holding `path`, ending in `/`. A folder's own path ends in `/` too. */
const parentOf = (path: string) => path.slice(0, path.lastIndexOf('/', path.length - 2) + 1);

// The last cursor per folder, so coming back from a viewer or a subfolder restores it.
const remembered = new Map<string, string>();

interface State {
  cursor: string | null;
  picked: ReadonlySet<string>;
  /** Where a range starts: the last entry selected or toggled. */
  anchor: string | null;
  /** True while the cursor entry is not selected. Only with nothing picked. */
  cursorOff: boolean;
}

const NONE: ReadonlySet<string> = new Set();
const EMPTY: State = { cursor: null, picked: NONE, anchor: null, cursorOff: false };

// One signal, written only through updaters: a write is not readable until the batch flushes, but
// an updater sees it, so operations compose.
const [state, setState] = createSignal<State>(EMPTY, { ownedWrite: true });

/** Path the keyboard is on in the browsed folder, or null. Reactive. */
export const cursor = () => state().cursor;
/** Paths chosen by a multi-select input. Reactive. */
export const picked = () => state().picked;
/** Path a range starts from, or null. Reactive. */
export const anchor = () => state().anchor;
/** True when a toggle or a clear left nothing selected. Reactive. */
export const cursorOff = () => state().cursorOff;
/** The cursor, under the name the write layer's tests read it by. */
export const selection = cursor;

/** Moves the cursor to `path` and selects only it. */
export function select(dir: string, path: string | null) {
  if (path == null) remembered.delete(norm(dir));
  else remembered.set(norm(dir), path);
  setState((s) =>
    s.cursor === path && s.anchor === path && !s.picked.size && !s.cursorOff
      ? s
      : { cursor: path, picked: NONE, anchor: path, cursorOff: false },
  );
}

/**
 * Adds `path` to the selection, or removes it. With nothing picked yet, `seed` (the entry already
 * selected, when it is on screen) is picked first. Removing the last entry, the one selected entry
 * included, leaves nothing selected.
 */
export function toggle(path: string, seed?: string | null) {
  remember(parentOf(path), path);
  setState((s) => {
    const single = !s.picked.size && !s.cursorOff;
    const next = new Set(single && seed && seed !== path ? [seed] : s.picked);
    // The one selected entry is the cursor's, so toggling it takes it out.
    if (!(single && s.cursor === path) && !next.delete(path)) next.add(path);
    return { cursor: path, picked: next, anchor: path, cursorOff: !next.size };
  });
}

/** Picks `path` alone, which starts a multi-selection. */
export function pickOnly(path: string) {
  remember(parentOf(path), path);
  setState({ cursor: path, picked: new Set([path]), anchor: path, cursorOff: false });
}

/**
 * Picks every path in `order` from the anchor (else the cursor, else the first) to `to`, and moves
 * the cursor to `to`. The anchor stays.
 */
export function selectRange(order: readonly string[], to: string) {
  const end = order.indexOf(to);
  if (end < 0) return;
  remember(parentOf(to), to);
  setState((s) => {
    let start = s.anchor == null ? -1 : order.indexOf(s.anchor);
    if (start < 0 && s.cursor != null) start = order.indexOf(s.cursor);
    if (start < 0) start = 0;
    return {
      cursor: to,
      picked: new Set(order.slice(Math.min(start, end), Math.max(start, end) + 1)),
      anchor: order[start],
      cursorOff: false,
    };
  });
}

/** Picks all of `order`. The cursor and the anchor stay. */
export function selectAll(order: readonly string[]) {
  setState((s) => ({ ...s, picked: new Set(order), cursorOff: false }));
}

/** Picks exactly `paths`. */
export function setPicked(paths: readonly string[]) {
  setState((s) => ({ ...s, picked: new Set(paths), cursorOff: false }));
}

/**
 * Clears a multi-selection, leaving nothing selected. The cursor stays where it is, and the next
 * range starts from it. With nothing picked it does nothing, so a plain single selection stays.
 */
export function clearPicked() {
  setState((s) => (s.picked.size ? { ...s, picked: NONE, anchor: s.cursor, cursorOff: true } : s));
}

/** Drops picked paths that are not in `order`. */
export function prune(order: readonly string[]) {
  setState((s) => {
    if (!s.picked.size) return s;
    const there = new Set(order);
    const kept = [...s.picked].filter((p) => there.has(p));
    if (kept.length === s.picked.size) return s;
    // An entry taken out of the selection doesn't come back when the rest of it goes.
    const cursorOff = !kept.length && s.cursor != null && !s.picked.has(s.cursor);
    return { ...s, picked: new Set(kept), cursorOff };
  });
}

export function remember(dir: string, path: string) {
  remembered.set(norm(dir), path);
}

export function recall(dir: string): string | null {
  return remembered.get(norm(dir)) ?? null;
}

/**
 * When moving from `from` up to its ancestor `to`, the child of `to` that leads back to `from`.
 * `/a/b/c/` to `/a/` gives `/a/b/`. Null when `to` is not an ancestor.
 */
export function childToward(from: string, to: string): string | null {
  const f = norm(from);
  const t = norm(to);
  if (f === t || !f.startsWith(t)) return null;
  const rest = f.slice(t.length);
  return t + rest.slice(0, rest.indexOf('/') + 1);
}

/** Test hook. */
export function resetSelection() {
  remembered.clear();
  setState(EMPTY);
}
