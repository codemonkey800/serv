// Incremental re-highlighting for the editor. The editor's text changes on every keystroke, but tokenizing a
// 1 MiB file in one call blocks for seconds. So the text is cut into chunks of about CHUNK_LINES lines, each
// tokenized from the grammar state the chunk before it ended in. An edit re-tokenizes the chunk it touched at once,
// and the chunks after it in short slices in the background, stopping as soon as a chunk ends in the state it had
// before the edit (even when the edit added or removed lines: the chunks after it keep their lines, so they keep
// their boundaries, shifted). Plain TypeScript: no DOM, no Solid, no Shiki.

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
  /**
   * Where each chunk starts. A fresh text is cut every CHUNK_LINES lines. An edit that adds or removes lines only
   * moves the starts after it, so the chunks after the edit keep their contents and their saved states.
   */
  let starts: number[] = [];
  /** Grammar state at the start of chunk c. Valid for c <= clean; states[0] is undefined. */
  let states: unknown[] = [undefined];
  /** Leading chunks whose HTML and end state are valid. */
  let clean = 0;
  /** After an edit: the state each later boundary (a line number, in the new text) had before it. For the early stop. */
  let cands: Map<number, unknown> | null = null;
  /** The line after the edit's changed run, in the new text. */
  let editEnd = 0;
  let first = true;
  let cancel: (() => void) | null = null;
  let disposed = false;

  const grid = (n: number) => Array.from({ length: Math.ceil(n / CHUNK_LINES) }, (_, i) => i * CHUNK_LINES);
  const boundary = (c: number) => (c < starts.length ? starts[c]! : lines.length);
  const chunkEnd = (c: number) => boundary(c + 1);
  const emit = () => opts.onChange(html.slice());

  const unschedule = () => {
    cancel?.();
    cancel = null;
  };

  const sameState = (a: unknown, b: unknown): boolean => {
    try {
      return !!tokenizer && tokenizer.same(a, b);
    } catch {
      return false;
    }
  };

  /** Tokenizes the first stale chunk. Returns whether any line's HTML changed. */
  function step(): boolean {
    const t = tokenizer;
    if (!t) return false;
    const c = clean;
    const start = starts[c]!;
    let end = chunkEnd(c);
    // An edit that added many lines to one chunk: do 32 now and leave the rest to the next step.
    if (end - start > 2 * CHUNK_LINES) {
      end = start + CHUNK_LINES;
      starts.splice(c + 1, 0, end);
    }
    const chunk = lines.slice(start, end);
    let res: { lines: string[]; state: unknown };
    try {
      res = t.tokenize(chunk.join('\n'), states[c]);
    } catch {
      // A grammar that throws: this chunk stays plain and nothing else is tokenized. Never rethrown.
      tokenizer = null;
      cands = null;
      let changed = false;
      for (let i = 0; i < chunk.length; i++) {
        const e = escapeHtml(chunk[i]!);
        if (html[start + i] !== e) {
          html[start + i] = e;
          changed = true;
        }
      }
      return changed;
    }
    // A tokenizer that returns another number of lines than it was given: keep the plain text, as the viewer does.
    const out = res.lines.length === chunk.length ? res.lines : chunk.map(escapeHtml);
    let changed = false;
    for (let i = 0; i < out.length; i++) {
      if (html[start + i] !== out[i]) {
        html[start + i] = out[i]!;
        changed = true;
      }
    }
    states.length = c + 1;
    states.push(res.state);
    clean = c + 1;

    // Early stop: this chunk reaches past the edit and ends in the state it ended in before, so every chunk after
    // it that was valid before the edit still is.
    if (cands && end >= editEnd && cands.has(end) && sameState(res.state, cands.get(end))) {
      let k = clean;
      while (k < starts.length && cands.has(boundary(k)) && cands.has(boundary(k + 1))) {
        states[k] = cands.get(boundary(k));
        k++;
      }
      states.length = k;
      if (cands.has(boundary(k))) states[k] = cands.get(boundary(k));
      else states.length = k;
      clean = k;
      cands = null;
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
    } while (tokenizer && clean < starts.length && now() - began < SLICE_MS);
    if (changed) emit();
    if (tokenizer && clean < starts.length) cancel = defer(slice, 0);
  }

  function schedule(ms: number) {
    unschedule();
    if (disposed || !tokenizer || clean >= starts.length) return;
    cancel = defer(slice, ms);
  }

  /** Index of the chunk holding `line`. */
  const chunkOf = (line: number) => {
    let c = 0;
    while (c + 1 < starts.length && starts[c + 1]! <= line) c++;
    return c;
  };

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
      const priorStarts = starts;
      lines = next;
      let guess: { from: number; to: number } | null = null;

      if (usable || !d || prev.length === 0) {
        html = usable ? usable.slice() : next.map(escapeHtml);
        starts = grid(next.length);
        states = [undefined];
        clean = 0;
        cands = null;
      } else {
        const head = html.slice(0, d.from);
        const mid = next.slice(d.from, d.newTo).map(escapeHtml);
        const tail = html.slice(d.oldTo);
        html = head.concat(mid, tail);
        const delta = d.newTo - d.oldTo;
        // Starts up to the edit stay; starts after its changed run move with it; starts inside it are gone.
        const ns: number[] = [];
        for (const s of priorStarts) {
          const moved = s <= d.from ? s : s >= d.oldTo ? s + delta : -1;
          if (moved >= 0 && moved < next.length && ns[ns.length - 1] !== moved) ns.push(moved);
        }
        if (ns[0] !== 0) ns.unshift(0);
        starts = ns;
        const cs = chunkOf(d.from);
        clean = Math.min(priorClean, cs);
        // The states the chunks after the edit had, to stop early once the re-tokenized text agrees with them.
        const kept = new Map<number, unknown>();
        for (let k = 0; k <= priorClean && k <= priorStarts.length; k++) {
          const s = k < priorStarts.length ? priorStarts[k]! : prev.length;
          if (s >= d.oldTo && !(s === d.from && s < d.oldTo)) kept.set(s + delta, priorStates[k]);
        }
        cands = kept.size ? kept : null;
        editEnd = d.newTo;
        states = priorStates.slice(0, clean + 1);
        // A chunk whose start state is not known yet cannot be tokenized exactly. Colour the changed lines of
        // it from a guess (the file start, or the last state known), leaving the other lines as they were.
        if (cs > priorClean) guess = { from: d.from, to: d.newTo };
      }

      const cs = d ? chunkOf(d.from) : 0;
      const chunkText = () => lines.slice(starts[cs]!, chunkEnd(cs)).join('\n');
      if (tokenizer && !usable && d && prev.length > 0) {
        if (clean === cs && cs < starts.length && chunkText().length <= SYNC_CHARS) {
          // The chunk holding the edit has a known start state and is small: colour it in this same tick.
          step();
        } else if (guess && chunkText().length <= SYNC_CHARS) {
          try {
            const t = tokenizer;
            const start = starts[cs]!;
            const res = t.tokenize(chunkText(), undefined);
            if (res.lines.length === chunkEnd(cs) - start) {
              for (let i = guess.from; i < Math.min(guess.to, chunkEnd(cs)); i++) html[i] = res.lines[i - start]!;
            }
          } catch {
            // Leave the changed lines plain: the background pass will meet the same error and stop.
          }
        }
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
        cands = null;
        html = lines.map(escapeHtml);
        emit();
        return;
      }
      tokenizer = t;
      clean = 0;
      states = [undefined];
      cands = null;
      if (starts.length === 0) starts = grid(lines.length);
      schedule(0);
    },

    dispose() {
      disposed = true;
      unschedule();
    },
  };
}
