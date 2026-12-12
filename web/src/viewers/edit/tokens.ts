// Incremental re-highlighting for the editor. The editor's text changes on every keystroke, but tokenizing a
// 1 MiB file in one call blocks for seconds. So the text is cut into chunks of CHUNK_LINES lines, each tokenized
// from the grammar state the chunk before it ended in. An edit re-tokenizes the chunk it touched at once, and the
// chunks after it in short slices in the background. Plain TypeScript: no DOM, no Solid, no Shiki.

import { escapeHtml } from '../../lib/highlight';

/** Lines per tokenizing step. One 32-line chunk of TSX is about 3 ms. */
export const CHUNK_LINES = 32;
/** The chunk holding an edit is re-tokenized in the same tick only when its text is at most this long. */
export const SYNC_CHARS = 4_000;
/** The longest a background slice runs before it yields. */
export const SLICE_MS = 8;
/** How long after an edit the background pass waits before it starts. */
export const DEBOUNCE_MS = 150;

/** What the model needs from a tokenizer. `LineTokenizer` in `lib/highlight` has the same shape. */
export interface Tokenizer<S = unknown> {
  /** Tokenizes `code` starting in `state`: one HTML fragment per line, and the state after the last line. */
  tokenize(code: string, state?: S): { lines: string[]; state: S | undefined };
  /** Whether tokenizing from `a` or from `b` gives the same result. False when it can't tell. */
  same(a: S | undefined, b: S | undefined): boolean;
}

/** Where two line arrays differ: `from` is the first changed line; `oldTo` and `newTo` end the changed run (exclusive) in each. Null when equal. */
export function diffLines(a: string[], b: string[]): { from: number; oldTo: number; newTo: number } | null {
  const min = Math.min(a.length, b.length);
  let from = 0;
  while (from < min && a[from] === b[from]) from++;
  if (from === a.length && from === b.length) return null;
  let tail = 0;
  while (tail < min - from && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  return { from, oldTo: a.length - tail, newTo: b.length - tail };
}

export interface Rehighlighter {
  /** New text. `seed` is ready-made HTML for exactly these lines (used when its length matches). */
  setLines(lines: string[], seed?: string[]): void;
  /** A tokenizer, or null for plain text. A new one (theme change) marks every chunk stale. */
  setTokenizer(t: Tokenizer | null): void;
  dispose(): void;
}

export function createRehighlighter(opts: {
  /** Called with a new array, one HTML string per line, whenever any line's HTML changed. */
  onChange: (html: string[]) => void;
  /** Test seams. Defaults: performance.now, and setTimeout returning a cancel function. */
  now?: () => number;
  defer?: (fn: () => void, ms: number) => () => void;
}): Rehighlighter {
  const now = opts.now ?? (() => performance.now());
  const defer =
    opts.defer ??
    ((fn: () => void, ms: number) => {
      const id = setTimeout(fn, ms);
      return () => clearTimeout(id);
    });

  let lines: string[] = [];
  let html: string[] = [];
  let tokenizer: Tokenizer | null = null;
  /** Grammar state at the start of chunk c. Valid for c <= clean; states[0] is undefined. */
  let states: unknown[] = [undefined];
  /** Leading chunks whose HTML and end state are valid. */
  let clean = 0;
  /** After an edit that kept the line count: the states from before it, for the early stop. */
  let oldStates: unknown[] | null = null;
  let oldClean = 0;
  /** The line after the edit's changed run, in the new text. */
  let editEnd = 0;
  let first = true;
  let cancel: (() => void) | null = null;
  let disposed = false;

  const chunkCount = () => Math.ceil(lines.length / CHUNK_LINES);
  const emit = () => opts.onChange(html.slice());

  const unschedule = () => {
    cancel?.();
    cancel = null;
  };

  /** Tokenizes the first stale chunk. Returns whether any line's HTML changed. */
  function step(): boolean {
    const t = tokenizer;
    if (!t) return false;
    const c = clean;
    const start = c * CHUNK_LINES;
    const end = Math.min(start + CHUNK_LINES, lines.length);
    const chunk = lines.slice(start, end);
    const res = t.tokenize(chunk.join('\n'), states[c]);
    // A tokenizer that returns another number of lines than it was given: keep the plain text, as the viewer does.
    const out = res.lines.length === chunk.length ? res.lines : chunk.map(escapeHtml);
    let changed = false;
    for (let i = 0; i < out.length; i++) {
      if (html[start + i] !== out[i]) {
        html[start + i] = out[i];
        changed = true;
      }
    }
    states.length = c + 1;
    states.push(res.state);
    clean = c + 1;

    // Early stop: the edit kept the line count, this chunk reaches past the edit and ends in the state it ended in
    // before, so every chunk after it that was valid still is.
    if (oldStates && clean <= oldClean && end >= editEnd && t.same(states[clean], oldStates[clean])) {
      states = states.concat(oldStates.slice(clean + 1, oldClean + 1));
      clean = oldClean;
      oldStates = null;
    }
    return changed;
  }

  function slice() {
    cancel = null;
    if (disposed || !tokenizer) return;
    const began = now();
    let changed = false;
    do {
      if (step()) changed = true;
    } while (clean < chunkCount() && now() - began < SLICE_MS);
    if (changed) emit();
    if (clean < chunkCount()) cancel = defer(slice, 0);
  }

  function schedule(ms: number) {
    unschedule();
    if (disposed || !tokenizer || clean >= chunkCount()) return;
    cancel = defer(slice, ms);
  }

  return {
    setLines(next, seed) {
      if (disposed) return;
      const prev = lines;
      const d = diffLines(prev, next);
      const usable = seed && seed.length === next.length ? seed : null;
      if (!d && !usable) return;
      unschedule();
      const wasFirst = first;
      first = false;
      const priorClean = clean;
      const priorStates = states;
      lines = next;

      if (usable) {
        html = usable.slice();
        clean = 0;
        states = [undefined];
        oldStates = null;
      } else if (d) {
        const head = html.slice(0, d.from);
        const mid = next.slice(d.from, d.newTo).map(escapeHtml);
        const tail = html.slice(d.oldTo);
        html = head.concat(mid, tail);
        const firstStale = Math.floor(d.from / CHUNK_LINES);
        clean = Math.min(priorClean, firstStale);
        if (prev.length === next.length) {
          oldStates = priorStates.slice(0, priorClean + 1);
          oldClean = priorClean;
          editEnd = d.newTo;
        } else {
          oldStates = null;
        }
        states = priorStates.slice(0, clean + 1);
      }

      // Sync step: the chunk holding the edit was tokenized before and is small, so colour it in this same tick.
      if (
        tokenizer &&
        !usable &&
        d &&
        clean < priorClean &&
        clean < chunkCount() &&
        lines.slice(clean * CHUNK_LINES, (clean + 1) * CHUNK_LINES).join('\n').length <= SYNC_CHARS
      ) {
        step();
      }
      emit();
      schedule(wasFirst || usable ? 0 : DEBOUNCE_MS);
    },

    setTokenizer(t) {
      if (disposed) return;
      unschedule();
      if (!t) {
        if (!tokenizer) return;
        tokenizer = null;
        clean = 0;
        states = [undefined];
        oldStates = null;
        html = lines.map(escapeHtml);
        emit();
        return;
      }
      tokenizer = t;
      clean = 0;
      states = [undefined];
      oldStates = null;
      schedule(0);
    },

    dispose() {
      disposed = true;
      unschedule();
    },
  };
}
