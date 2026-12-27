import { flush } from 'solid-js';
import { beforeEach, describe, expect, it } from 'vitest';
import {
  anchor,
  childToward,
  clearPicked,
  cursor,
  cursorOff,
  pickOnly,
  picked,
  prune,
  recall,
  remember,
  resetSelection,
  select,
  selectAll,
  selectRange,
  setPicked,
  toggle,
} from './selection';

const D = '/d/';
const [A, B, C, E, F] = ['a', 'b', 'c', 'e', 'f'].map((n) => D + n);
const ORDER = [A, B, C, E, F];

/** The state once the batch has flushed. */
function now() {
  flush();
  return { cursor: cursor(), anchor: anchor(), picked: [...picked()].sort() };
}

beforeEach(() => {
  resetSelection();
  flush();
});

describe('select', () => {
  it('moves the cursor, sets the anchor and empties the picked set', () => {
    selectAll(ORDER);
    select(D, B);
    expect(now()).toEqual({ cursor: B, anchor: B, picked: [] });
    expect(recall(D)).toBe(B);
  });

  it('clears and forgets with null', () => {
    select(D, B);
    select(D, null);
    expect(now()).toEqual({ cursor: null, anchor: null, picked: [] });
    expect(recall(D)).toBeNull();
  });
});

describe('toggle', () => {
  it('adds and removes a path, moving the cursor and the anchor to it', () => {
    toggle(B);
    expect(now()).toEqual({ cursor: B, anchor: B, picked: [B] });
    toggle(C);
    expect(now()).toEqual({ cursor: C, anchor: C, picked: [B, C] });
    toggle(B);
    expect(now()).toEqual({ cursor: B, anchor: B, picked: [C] });
    expect(recall(D)).toBe(B);
  });

  it('starts from the seed when nothing is picked', () => {
    select(D, A);
    toggle(C, A);
    expect(now().picked).toEqual([A, C]);
  });

  it('ignores the seed once something is picked, and a seed that is the path itself', () => {
    toggle(B);
    toggle(C, A);
    expect(now().picked).toEqual([B, C]);
    resetSelection();
    toggle(A, A);
    expect(now().picked).toEqual([A]);
  });

  it('takes the one selected entry out, and puts it back picked', () => {
    select(D, B);
    toggle(B, B);
    expect(now()).toEqual({ cursor: B, anchor: B, picked: [] });
    expect(cursorOff()).toBe(true);
    toggle(B);
    expect(now().picked).toEqual([B]);
    expect(cursorOff()).toBe(false);
  });

  it('leaves nothing selected after the last picked entry, until something selects again', () => {
    toggle(B);
    toggle(C);
    toggle(B);
    toggle(C);
    expect(now()).toEqual({ cursor: C, anchor: C, picked: [] });
    expect(cursorOff()).toBe(true);
    // The deselected cursor entry doesn't seed the next pick.
    toggle(E, C);
    expect(now().picked).toEqual([E]);
    toggle(E);
    // Selecting the same entry again selects it.
    select(D, E);
    flush();
    expect(cursorOff()).toBe(false);
  });

  it('remembers the folder of a toggled folder', () => {
    toggle('/d/sub/');
    expect(recall(D)).toBe('/d/sub/');
  });
});

describe('pickOnly', () => {
  it('picks one path alone', () => {
    selectAll(ORDER);
    pickOnly(C);
    expect(now()).toEqual({ cursor: C, anchor: C, picked: [C] });
    expect(recall(D)).toBe(C);
  });
});

describe('selectRange', () => {
  it('picks from the anchor down, and shrinks and flips around it', () => {
    select(D, B);
    selectRange(ORDER, E);
    expect(now()).toEqual({ cursor: E, anchor: B, picked: [B, C, E] });
    selectRange(ORDER, C);
    expect(now()).toEqual({ cursor: C, anchor: B, picked: [B, C] });
    selectRange(ORDER, A);
    expect(now()).toEqual({ cursor: A, anchor: B, picked: [A, B] });
    expect(recall(D)).toBe(A);
  });

  it('starts at the cursor without an anchor in the order, and keeps that start', () => {
    select(D, B);
    selectAll(ORDER);
    // The anchor is filtered out, the cursor is still shown.
    toggle(E);
    selectRange([A, B, C, F], B);
    expect(now()).toMatchObject({ cursor: B, anchor: A, picked: [A, B] });
  });

  it('uses the cursor when the anchor is gone', () => {
    select(D, F);
    toggle(B);
    select(D, C);
    selectRange(ORDER, E);
    expect(now()).toEqual({ cursor: E, anchor: C, picked: [C, E] });
  });

  it('starts at the first entry with no anchor or cursor, and keeps that start', () => {
    selectRange(ORDER, B);
    expect(now()).toEqual({ cursor: B, anchor: A, picked: [A, B] });
    selectRange(ORDER, C);
    expect(now()).toEqual({ cursor: C, anchor: A, picked: [A, B, C] });
  });

  it('does nothing for a target that is not in the order', () => {
    select(D, B);
    selectRange(ORDER, '/d/zz');
    expect(now()).toEqual({ cursor: B, anchor: B, picked: [] });
  });
});

describe('the picked set', () => {
  it('selectAll picks everything and leaves the cursor and anchor', () => {
    select(D, B);
    selectAll(ORDER);
    expect(now()).toEqual({ cursor: B, anchor: B, picked: ORDER });
  });

  it('setPicked replaces it, clearPicked leaves nothing selected, and the cursor stays', () => {
    select(D, B);
    setPicked([C, E]);
    expect(now()).toEqual({ cursor: B, anchor: B, picked: [C, E] });
    clearPicked();
    expect(now()).toEqual({ cursor: B, anchor: B, picked: [] });
    expect(cursorOff()).toBe(true);
    // Selecting again, the cursor entry too, starts from nothing.
    toggle(C, B);
    expect(now().picked).toEqual([C]);
  });

  it('a range after clearPicked starts from the cursor, not the old anchor', () => {
    select(D, A);
    selectRange(ORDER, C);
    clearPicked();
    expect(now()).toEqual({ cursor: C, anchor: C, picked: [] });
    selectRange(ORDER, E);
    expect(now()).toEqual({ cursor: E, anchor: C, picked: ORDER.slice(ORDER.indexOf(C), ORDER.indexOf(E) + 1) });
  });

  it('clearPicked leaves a plain single selection alone', () => {
    select(D, B);
    clearPicked();
    expect(now()).toEqual({ cursor: B, anchor: B, picked: [] });
    expect(cursorOff()).toBe(false);
  });

  it('prune drops what is not in the order, and keeps the set when nothing is gone', () => {
    setPicked([B, C, E]);
    flush();
    const before = picked();
    prune(ORDER);
    flush();
    expect(picked()).toBe(before);
    prune([A, C]);
    expect(now().picked).toEqual([C]);
    prune([]);
    expect(now().picked).toEqual([]);
  });

  it('prune keeps a toggled-off cursor entry out when the rest goes', () => {
    select(D, A);
    selectAll([A, B]);
    toggle(A);
    prune([A]);
    expect(now().picked).toEqual([]);
    expect(cursorOff()).toBe(true);
    // A cursor entry that was picked stays the selection.
    resetSelection();
    selectRange(ORDER, B);
    prune([]);
    flush();
    expect(cursorOff()).toBe(false);
  });

  it('composes operations made in one batch', () => {
    toggle(A);
    toggle(B);
    toggle(C);
    prune([A, C]);
    expect(now()).toMatchObject({ cursor: C, picked: [A, C] });
  });
});

describe('memory', () => {
  it('remembers a cursor per folder, with or without the trailing slash', () => {
    remember('/x', '/x/a');
    remember('/y/', '/y/b');
    expect(recall('/x/')).toBe('/x/a');
    expect(recall('/y')).toBe('/y/b');
  });

  it('finds the child that leads back', () => {
    expect(childToward('/a/b/c/', '/a/')).toBe('/a/b/');
    expect(childToward('/a/', '/a/b/')).toBeNull();
  });

  it('resetSelection empties everything', () => {
    select(D, B);
    selectAll(ORDER);
    resetSelection();
    expect(now()).toEqual({ cursor: null, anchor: null, picked: [] });
    expect(recall(D)).toBeNull();
  });
});
