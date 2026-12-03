import Papa from 'papaparse';

/** Files larger than this parse only their first `TABLE_MAX` bytes. */
export const TABLE_MAX = 50 * 1024 * 1024;

export interface Table {
  /** Every parsed row, padded to `cols` cells. The header row, if any, is still row 0. */
  rows: string[][];
  cols: number;
  /** The rows had different lengths and short ones were padded. */
  ragged: boolean;
}

/** Tab for `.tsv` (and `.tab`), comma otherwise. */
export function delimiterFor(name: string): ',' | '\t' {
  return /\.(tsv|tab)$/i.test(name) ? '\t' : ',';
}

/**
 * Parses delimited text into a rectangular grid. A trailing partial line is dropped when the text
 * was cut short (`truncated`), and ragged rows are padded with empty cells.
 */
export function parseTable(text: string, delimiter: string, truncated = false): Table {
  if (text.charCodeAt(0) === 0xfeff) text = text.slice(1);
  if (truncated) {
    const nl = text.lastIndexOf('\n');
    if (nl > 0) text = text.slice(0, nl);
  }
  const res = Papa.parse<string[]>(text, { delimiter, skipEmptyLines: true });
  const rows = res.data;
  let cols = 0;
  for (const r of rows) if (r.length > cols) cols = r.length;
  let ragged = false;
  for (const r of rows) {
    if (r.length < cols) {
      ragged = true;
      for (let i = r.length; i < cols; i++) r.push('');
    }
  }
  return { rows, cols, ragged };
}

const NUM = /^[+\-−]?(?:\d{1,3}(?:,\d{3})+|\d+)?(?:\.\d+)?(?:[eE][+-]?\d+)?%?$/;

/** The cell as a number, or null when it isn't one. Accepts thousands commas, `−` and a `%`. */
export function toNumber(s: string): number | null {
  const t = s.trim();
  if (!t || !/\d/.test(t) || !NUM.test(t)) return null;
  const n = Number(t.replace(/,/g, '').replace('−', '-').replace(/%$/, ''));
  return Number.isFinite(n) ? n : null;
}

/** How many header cells to sample against the body. */
const HEADER_SAMPLE = 200;

/**
 * Guesses whether row 0 is a header: its cells are all filled, none is a number, they're unique,
 * and none of them repeats in its own column below.
 */
export function detectHeader(rows: string[][]): boolean {
  const head = rows[0];
  if (!head || head.length === 0) return false;
  const seen = new Set<string>();
  for (const c of head) {
    const t = c.trim();
    if (!t || toNumber(t) !== null || seen.has(t)) return false;
    seen.add(t);
  }
  const end = Math.min(rows.length, HEADER_SAMPLE + 1);
  for (let r = 1; r < end; r++) {
    const row = rows[r]!;
    for (let c = 0; c < head.length; c++) if (row[c]?.trim() === head[c]!.trim()) return false;
  }
  return true;
}

export type SortDir = 'asc' | 'desc';

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

/**
 * Order of two cells, ascending. Numbers compare as numbers and come before text, which compares
 * naturally. Blank cells are handled by `sortRows`, which always puts them last.
 */
export function compareCells(a: string, b: string): number {
  const na = toNumber(a);
  const nb = toNumber(b);
  if (na !== null && nb !== null) return na - nb;
  if (na !== null) return -1;
  if (nb !== null) return 1;
  return collator.compare(a, b);
}

/** Indices of `rows` sorted by column `col`. Stable, with blank cells last in either direction. */
export function sortRows(rows: string[][], idx: number[], col: number, dir: SortDir): number[] {
  const sign = dir === 'asc' ? 1 : -1;
  return idx.slice().sort((i, j) => {
    const a = rows[i]![col] ?? '';
    const b = rows[j]![col] ?? '';
    const ba = a.trim() === '';
    const bb = b.trim() === '';
    if (ba || bb) return ba === bb ? i - j : ba ? 1 : -1;
    return sign * compareCells(a, b) || i - j;
  });
}

/** Indices of `idx` whose row has a cell containing `q`, ignoring case. */
export function filterRows(haystack: string[], idx: number[], q: string): number[] {
  const needle = q.trim().toLowerCase();
  if (!needle) return idx;
  return idx.filter((i) => haystack[i]!.includes(needle));
}

/** Per-row lowercase search text, cells joined with a separator no query contains. */
export function searchText(rows: string[][]): string[] {
  return rows.map((r) => r.join('\u0000').toLowerCase());
}

/** True when most filled cells of column `col` in the body are numbers. */
export function isNumericColumn(rows: string[][], start: number, col: number, sample = 500): boolean {
  let nums = 0;
  let filled = 0;
  const end = Math.min(rows.length, start + sample);
  for (let r = start; r < end; r++) {
    const v = rows[r]![col] ?? '';
    if (!v.trim()) continue;
    filled++;
    if (toNumber(v) !== null) nums++;
  }
  return filled > 0 && nums / filled >= 0.8;
}
