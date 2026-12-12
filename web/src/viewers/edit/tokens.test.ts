import { describe, expect, it } from 'vitest';
import { escapeHtml } from '../../lib/highlight';
import {
  CHUNK_LINES,
  createRehighlighter,
  DEBOUNCE_MS,
  diffLines,
  SLICE_MS,
  SYNC_CHARS,
  type Tokenizer,
} from './tokens';

/** State is "inside a block comment". Lines that start in a comment or open one are wrapped in <i>. */
function toyTokenizer(opts: { cost?: () => void; same?: (a: boolean | undefined, b: boolean | undefined) => boolean } = {}) {
  const calls: { code: string; state: boolean | undefined }[] = [];
  const tokenizer: Tokenizer<boolean> = {
    tokenize(code, state) {
      calls.push({ code, state });
      opts.cost?.();
      let inside = !!state;
      const out = code.split('\n').map(line => {
        const wrap = inside || line.includes('/*');
        for (let i = 0; i < line.length - 1; i++) {
          const two = line.slice(i, i + 2);
          if (!inside && two === '/*') inside = true;
          else if (inside && two === '*/') inside = false;
        }
        return wrap ? `<i>${escapeHtml(line)}</i>` : escapeHtml(line);
      });
      return { lines: out, state: inside };
    },
    same: opts.same ?? ((a, b) => !!a === !!b),
  };
  return { tokenizer, calls };
}

/** Whole-text reference: what a single tokenize call gives. */
const expected = (lines: string[]) => toyTokenizer().tokenizer.tokenize(lines.join('\n')).lines;

function harness(opts: { tick?: number; same?: (a: boolean | undefined, b: boolean | undefined) => boolean } = {}) {
  let clock = 0;
  const timers: { fn: () => void; ms: number; live: boolean }[] = [];
  const seen: string[][] = [];
  const tok = toyTokenizer({ cost: () => (clock += opts.tick ?? 0), same: opts.same });
  const r = createRehighlighter({
    onChange: html => seen.push(html),
    now: () => clock,
    defer: (fn, ms) => {
      const t = { fn, ms, live: true };
      timers.push(t);
      return () => {
        t.live = false;
      };
    },
  });
  const pending = () => timers.filter(t => t.live);
  /** Runs the next pending timer. False when there is none. */
  const runOne = () => {
    const t = pending()[0];
    if (!t) return false;
    t.live = false;
    t.fn();
    return true;
  };
  const flush = () => {
    for (let i = 0; i < 10_000; i++) if (!runOne()) return;
    throw new Error('did not settle');
  };
  return { r, tok, seen, pending, runOne, flush, last: () => seen[seen.length - 1] };
}

/** `n` plain lines; `at` maps a line index to its text. */
const doc = (n: number, at: Record<number, string> = {}) => Array.from({ length: n }, (_, i) => at[i] ?? `line ${i}`);

describe('diffLines', () => {
  it('is null for equal arrays, including two empty ones', () => {
    expect(diffLines(['a', 'b'], ['a', 'b'])).toBeNull();
    expect(diffLines([], [])).toBeNull();
  });

  it('finds an in-line change', () => {
    expect(diffLines(['a', 'b', 'c'], ['a', 'x', 'c'])).toEqual({ from: 1, oldTo: 2, newTo: 2 });
  });

  it('finds an insert', () => {
    expect(diffLines(['a', 'c'], ['a', 'b', 'c'])).toEqual({ from: 1, oldTo: 1, newTo: 2 });
  });

  it('finds a delete', () => {
    expect(diffLines(['a', 'b', 'c'], ['a', 'c'])).toEqual({ from: 1, oldTo: 2, newTo: 1 });
  });

  it('finds changes at both ends', () => {
    expect(diffLines(['a', 'b', 'c', 'd'], ['x', 'b', 'c', 'y'])).toEqual({ from: 0, oldTo: 4, newTo: 4 });
  });

  it('handles an empty side', () => {
    expect(diffLines([], ['a'])).toEqual({ from: 0, oldTo: 0, newTo: 1 });
    expect(diffLines(['a', 'b'], [])).toEqual({ from: 0, oldTo: 2, newTo: 0 });
  });

  it('does not overlap the prefix and the suffix when lines repeat', () => {
    expect(diffLines(['a', 'a'], ['a', 'a', 'a'])).toEqual({ from: 2, oldTo: 2, newTo: 3 });
  });
});

describe('createRehighlighter', () => {
  it('shows plain escaped text before there is a tokenizer', () => {
    const h = harness();
    h.r.setLines(['<a>', 'b']);
    expect(h.last()).toEqual(['&lt;a&gt;', 'b']);
    expect(h.pending()).toHaveLength(0);
  });

  it('tokenizes every chunk in the background once a tokenizer is set', () => {
    const h = harness();
    const lines = doc(CHUNK_LINES * 2 + 5, { 3: '/* a */' });
    h.r.setLines(lines);
    h.r.setTokenizer(h.tok.tokenizer);
    expect(h.pending()[0].ms).toBe(0);
    h.flush();
    expect(h.last()).toEqual(expected(lines));
    expect(h.tok.calls).toHaveLength(3);
  });

  it('keeps every other line identical and colours the edited line in the same call', () => {
    const h = harness();
    const lines = doc(100);
    h.r.setLines(lines);
    h.r.setTokenizer(h.tok.tokenizer);
    h.flush();
    const before = h.last();
    const n = h.seen.length;
    const calls = h.tok.calls.length;

    h.r.setLines(doc(100, { 40: 'x /* y */' }));
    expect(h.seen).toHaveLength(n + 1);
    const after = h.last();
    expect(after).not.toBe(before);
    expect(after[40]).toBe('<i>x /* y */</i>');
    expect(h.tok.calls).toHaveLength(calls + 1);
    for (let i = 0; i < 100; i++) if (i !== 40) expect(after[i]).toBe(before[i]);
  });

  it('shifts the HTML of the lines below an insert and a delete', () => {
    const h = harness();
    const base = doc(100, { 60: '/* c */' });
    h.r.setLines(base);
    h.r.setTokenizer(h.tok.tokenizer);
    h.flush();
    const old = h.last();

    h.r.setLines([...base.slice(0, 10), 'new', ...base.slice(10)]);
    const inserted = h.last();
    expect(inserted).toHaveLength(101);
    expect(inserted[10]).toBe('new');
    expect(inserted[61]).toBe(old[60]);
    expect(inserted[100]).toBe(old[99]);
    h.flush();

    h.r.setLines(base.slice(0, 10).concat(base.slice(11)));
    const deleted = h.last();
    expect(deleted).toHaveLength(99);
    expect(deleted[59]).toBe(old[60]);
    h.flush();
    expect(h.last()).toEqual(expected(base.slice(0, 10).concat(base.slice(11))));
  });

  it('spreads an unclosed comment to later chunks over several slices, and closing it restores them', () => {
    const h = harness({ tick: 5 });
    const plain = doc(CHUNK_LINES * 5);
    h.r.setLines(plain);
    h.r.setTokenizer(h.tok.tokenizer);
    h.flush();

    const open = doc(CHUNK_LINES * 5, { 5: '/* open' });
    h.r.setLines(open);
    // The chunk with the edit is coloured at once; the later ones wait for the background pass.
    expect(h.last()[6]).toBe('<i>line 6</i>');
    expect(h.last()[CHUNK_LINES + 1]).toBe(`line ${CHUNK_LINES + 1}`);
    let slices = 0;
    while (h.runOne()) slices++;
    expect(slices).toBeGreaterThan(1);
    expect(h.last()).toEqual(expected(open));
    expect(h.last()[CHUNK_LINES * 5 - 1]).toBe(`<i>line ${CHUNK_LINES * 5 - 1}</i>`);

    h.r.setLines(plain);
    h.flush();
    expect(h.last()).toEqual(expected(plain));
  });

  describe('early stop', () => {
    const settled = (h: ReturnType<typeof harness>, lines: string[]) => {
      h.r.setLines(lines);
      h.r.setTokenizer(h.tok.tokenizer);
      h.flush();
      h.tok.calls.length = 0;
    };

    it('tokenizes one chunk when an in-line edit keeps the grammar state', () => {
      const h = harness();
      settled(h, doc(CHUNK_LINES * 6));
      h.r.setLines(doc(CHUNK_LINES * 6, { 70: 'edited' }));
      h.flush();
      expect(h.tok.calls).toHaveLength(1);
    });

    it('keeps going to the end when the state differs, then stops being needed', () => {
      const h = harness();
      settled(h, doc(CHUNK_LINES * 6));
      h.r.setLines(doc(CHUNK_LINES * 6, { 70: '/* open' }));
      h.flush();
      expect(h.tok.calls).toHaveLength(4);
    });

    it('does not stop early when the line count changed', () => {
      const h = harness();
      settled(h, doc(CHUNK_LINES * 6));
      h.r.setLines([...doc(CHUNK_LINES * 6).slice(0, 70), 'extra', ...doc(CHUNK_LINES * 6).slice(70)]);
      h.flush();
      // Chunks 2 to 6 of the new text (193 lines = 7 chunks).
      expect(h.tok.calls).toHaveLength(5);
    });

    it('does not stop early when `same` always says no', () => {
      const h = harness({ same: () => false });
      settled(h, doc(CHUNK_LINES * 6));
      h.r.setLines(doc(CHUNK_LINES * 6, { 70: 'edited' }));
      h.flush();
      expect(h.tok.calls).toHaveLength(4);
    });

    it('does not stop at a chunk before the end of a multi-chunk edit', () => {
      const h = harness();
      settled(h, doc(CHUNK_LINES * 6));
      const edited = doc(CHUNK_LINES * 6, { 40: 'a', 41: 'b', 100: '/* c */' });
      h.r.setLines(edited);
      h.flush();
      expect(h.last()).toEqual(expected(edited));
      expect(h.tok.calls.length).toBeGreaterThanOrEqual(3);
    });
  });

  it('stops a slice once the clock passes SLICE_MS, and waits DEBOUNCE_MS after an edit', () => {
    const h = harness({ tick: 5 });
    const lines = doc(CHUNK_LINES * 7);
    h.r.setLines(lines);
    h.r.setTokenizer(h.tok.tokenizer);
    expect(h.tok.calls).toHaveLength(0);
    h.runOne();
    // 5 ms a chunk: the second chunk takes the slice past SLICE_MS, so it stops there.
    expect(SLICE_MS).toBeGreaterThan(5);
    expect(SLICE_MS).toBeLessThan(10);
    expect(h.tok.calls).toHaveLength(2);
    expect(h.pending()[0].ms).toBe(0);
    h.flush();

    h.tok.calls.length = 0;
    h.r.setLines(doc(CHUNK_LINES * 7, { 100: '/* open' }));
    // The sync step ran for the edited chunk; the rest is still waiting for the debounce.
    expect(h.tok.calls).toHaveLength(1);
    expect(h.pending()).toHaveLength(1);
    expect(h.pending()[0].ms).toBe(DEBOUNCE_MS);
  });

  it('restarts from the earlier chunk on a second edit during a pass and leaves no stale line', () => {
    const h = harness({ tick: 5 });
    h.r.setLines(doc(CHUNK_LINES * 8));
    h.r.setTokenizer(h.tok.tokenizer);
    h.flush();

    const first = doc(CHUNK_LINES * 8, { 3: '/* open' });
    h.r.setLines(first);
    h.runOne();
    h.runOne();

    const second = doc(CHUNK_LINES * 8, { 3: '/* open', 40: '*/ closed' });
    h.r.setLines(second);
    h.runOne();

    const third = doc(CHUNK_LINES * 8, { 40: '*/ closed', 200: '/* late' });
    h.r.setLines(third);
    h.flush();
    expect(h.last()).toEqual(expected(third));
  });

  it('matches a whole-text pass after random edits and partial passes', () => {
    let seed = 12345;
    const rand = (n: number) => {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      return seed % n;
    };
    const pieces = ['a', 'b /* c', 'd */ e', '/* f */', 'g', '*/', '/*'];
    for (let round = 0; round < 15; round++) {
      const h = harness({ tick: 3 });
      let lines = Array.from({ length: 40 + rand(200) }, () => pieces[rand(pieces.length)]);
      h.r.setLines(lines);
      h.r.setTokenizer(h.tok.tokenizer);
      for (let edit = 0; edit < 25; edit++) {
        const next = lines.slice();
        const at = rand(next.length);
        const kind = rand(3);
        if (kind === 0) next[at] = pieces[rand(pieces.length)];
        else if (kind === 1) next.splice(at, 0, pieces[rand(pieces.length)]);
        else if (next.length > 1) next.splice(at, 1 + rand(3));
        lines = next;
        h.r.setLines(lines);
        for (let i = rand(4); i > 0; i--) h.runOne();
      }
      h.flush();
      expect(h.last()).toEqual(expected(lines));
    }
  });

  it('shows a seed as is, then re-tokenizes in the background', () => {
    const h = harness();
    const lines = doc(10);
    const seed = lines.map(l => `<s>${l}</s>`);
    h.r.setTokenizer(h.tok.tokenizer);
    h.r.setLines(lines, seed);
    expect(h.last()).toEqual(seed);
    expect(h.last()).not.toBe(seed);
    expect(h.tok.calls).toHaveLength(0);
    h.flush();
    expect(h.last()).toEqual(expected(lines));
  });

  it('ignores a seed of the wrong length', () => {
    const h = harness();
    h.r.setLines(['a', 'b'], ['<s>a</s>']);
    expect(h.last()).toEqual(['a', 'b']);
  });

  it('escapes everything for a null tokenizer and schedules no work', () => {
    const h = harness();
    h.r.setLines(doc(70, { 2: '/* <x>' }));
    h.r.setTokenizer(h.tok.tokenizer);
    h.flush();
    expect(h.last()[2]).toBe('<i>/* &lt;x&gt;</i>');
    h.r.setTokenizer(null);
    expect(h.last()).toEqual(doc(70, { 2: '/* <x>' }).map(escapeHtml));
    expect(h.pending()).toHaveLength(0);
    h.r.setLines(doc(70, { 2: 'plain' }));
    expect(h.pending()).toHaveLength(0);
  });

  it('keeps a seed when told there is still no tokenizer', () => {
    const h = harness();
    const seed = ['<s>a</s>'];
    h.r.setLines(['a'], seed);
    h.r.setTokenizer(null);
    expect(h.last()).toEqual(seed);
  });

  it('redoes every chunk for a new tokenizer', () => {
    const h = harness();
    const lines = doc(CHUNK_LINES * 3);
    h.r.setLines(lines);
    h.r.setTokenizer(h.tok.tokenizer);
    h.flush();
    const other = toyTokenizer();
    h.r.setTokenizer(other.tokenizer);
    h.flush();
    expect(other.calls).toHaveLength(3);
  });

  it('cancels its timer on dispose', () => {
    const h = harness();
    h.r.setLines(doc(CHUNK_LINES * 3));
    h.r.setTokenizer(h.tok.tokenizer);
    expect(h.pending()).toHaveLength(1);
    h.r.dispose();
    expect(h.pending()).toHaveLength(0);
    const n = h.seen.length;
    h.r.setLines(['x']);
    expect(h.seen).toHaveLength(n);
  });

  it('has no sync step for a chunk over SYNC_CHARS', () => {
    const h = harness();
    const wide = 'w'.repeat(Math.ceil(SYNC_CHARS / CHUNK_LINES) + 10);
    const lines = Array.from({ length: CHUNK_LINES * 2 }, () => wide);
    h.r.setLines(lines);
    h.r.setTokenizer(h.tok.tokenizer);
    h.flush();
    h.tok.calls.length = 0;
    const edited = lines.slice();
    edited[3] = '/* ' + wide;
    h.r.setLines(edited);
    expect(h.tok.calls).toHaveLength(0);
    expect(h.last()[3]).toBe(escapeHtml(edited[3]));
    h.flush();
    expect(h.last()).toEqual(expected(edited));
  });

  it('has no sync step for a chunk that was never tokenized', () => {
    const h = harness();
    h.r.setLines(doc(CHUNK_LINES * 2));
    h.r.setTokenizer(h.tok.tokenizer);
    h.r.setLines(doc(CHUNK_LINES * 2, { 3: '/* x */' }));
    expect(h.tok.calls).toHaveLength(0);
    expect(h.last()[3]).toBe('/* x */');
    h.flush();
    expect(h.last()).toEqual(expected(doc(CHUNK_LINES * 2, { 3: '/* x */' })));
  });

  it('keeps the escaped text for a chunk when the tokenizer returns the wrong number of lines', () => {
    const h = harness();
    const bad: Tokenizer<boolean> = { tokenize: () => ({ lines: ['only one'], state: false }), same: () => true };
    h.r.setLines(['<a>', 'b']);
    h.r.setTokenizer(bad);
    h.flush();
    expect(h.last()).toEqual(['&lt;a&gt;', 'b']);
  });
});
