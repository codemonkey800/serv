// How many visual lines each source line takes in a wrapping field, and where each one starts. With wrap on a long
// line takes several rows, so a row's position is the sum of the heights above it. The layer draws only the rows in
// view and needs that sum to place them; it counts lines (whole numbers of the field's own line pitch), never
// pixels, so rounding cannot add up over 19,000 lines.

export class LineMap {
  private counts: number[] = [];
  /** prefix[i] is the visual lines before line i; prefix[n] is the total. */
  private prefix: number[] = [0];
  private stale = false;

  get length() {
    return this.counts.length;
  }

  /** `n` lines of one visual line each: what a line is until it is measured. */
  reset(n: number) {
    this.counts = new Array<number>(n).fill(1);
    this.stale = true;
  }

  /** Mirrors a text edit: lines [from, oldTo) became [from, newTo). New lines count as one until measured. */
  splice(from: number, oldTo: number, newTo: number) {
    this.counts.splice(from, oldTo - from, ...new Array<number>(Math.max(0, newTo - from)).fill(1));
    this.stale = true;
  }

  get(i: number): number {
    return this.counts[i] ?? 1;
  }

  /** Records a measured count. */
  set(i: number, count: number) {
    if (i < 0 || i >= this.counts.length || this.counts[i] === count) return;
    this.counts[i] = count;
    this.stale = true;
  }

  private build() {
    if (!this.stale) return;
    const n = this.counts.length;
    const p = this.prefix.length === n + 1 ? this.prefix : new Array<number>(n + 1);
    let sum = 0;
    for (let i = 0; i < n; i++) {
      p[i] = sum;
      sum += this.counts[i]!;
    }
    p[n] = sum;
    this.prefix = p;
    this.stale = false;
  }

  /** Visual lines above line `i`. */
  before(i: number): number {
    this.build();
    return this.prefix[Math.max(0, Math.min(i, this.counts.length))]!;
  }

  /** The line that holds visual line `v` (clamped to the first and last line). */
  lineAt(v: number): number {
    this.build();
    const n = this.counts.length;
    if (n === 0 || v <= 0) return 0;
    let lo = 0;
    let hi = n - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (this.prefix[mid]! <= v) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  }
}

/**
 * Visual line counts of `lines[from..to)` when each is laid out alone in a column `width` px wide, in the font and
 * wrapping of `host`'s styles (a hidden box inside the layer). `pitch` is the height of one line. One layout for the
 * whole range, so a screenful costs a fraction of a millisecond and the whole 19,000 lines about 100 ms, once.
 */
export function countLines(host: HTMLElement, lines: string[], from: number, to: number, width: number, pitch: number): number[] {
  host.style.width = `${width}px`;
  host.style.setProperty('--lh', `${pitch}px`);
  const add = document.createDocumentFragment();
  for (let i = from; i < to; i++) {
    const row = document.createElement('div');
    row.textContent = lines[i] ?? '';
    add.append(row);
  }
  host.textContent = '';
  host.append(add);
  const out: number[] = [];
  for (const row of host.children) out.push(Math.max(1, Math.round((row as HTMLElement).offsetHeight / pitch)));
  host.textContent = '';
  return out;
}
