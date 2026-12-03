// Find in document: page text built from pdf.js text content, and match bookkeeping.

/** The text items of a page, in the order pdf.js's TextLayer renders them. */
export interface TextItemLike {
  str?: string;
  hasEOL?: boolean;
}

export interface PageText {
  /** Lowercased page text: items joined, with a space for each line end. */
  text: string;
  /** Start offset of each item in `text`. Parallel to the TextLayer's text divs. */
  starts: number[];
  /** Length of each item. */
  lens: number[];
}

export interface Match {
  /** 0-based page index. */
  page: number;
  start: number;
  end: number;
}

/** Lowercases without changing the length, so offsets still line up with the item text. */
function lower(s: string): string {
  const l = s.toLowerCase();
  return l.length === s.length ? l : s;
}

/** Builds the searchable text of a page. Items without `str` are marked-content markers. */
export function pageText(items: readonly TextItemLike[]): PageText {
  let text = '';
  const starts: number[] = [];
  const lens: number[] = [];
  for (const it of items) {
    if (it.str === undefined) continue;
    starts.push(text.length);
    lens.push(it.str.length);
    text += lower(it.str);
    if (it.hasEOL) text += ' ';
  }
  return { text, starts, lens };
}

/** Trims the query and collapses its whitespace; matching ignores case. */
export function normalizeQuery(q: string): string {
  return lower(q.trim().replace(/\s+/g, ' '));
}

/** Every match of `query` (already normalized) on one page. */
export function findIn(pt: PageText, query: string, page: number): Match[] {
  const out: Match[] = [];
  if (!query) return out;
  const text = pt.text.replace(/\s/g, ' ');
  let i = text.indexOf(query);
  while (i >= 0) {
    out.push({ page, start: i, end: i + query.length });
    i = text.indexOf(query, i + query.length);
  }
  return out;
}

/** The next match index, wrapping at both ends. -1 when there are no matches. */
export function stepMatch(i: number, n: number, dir: 1 | -1): number {
  if (n <= 0) return -1;
  if (i < 0) return dir > 0 ? 0 : n - 1;
  return (((i + dir) % n) + n) % n;
}

/** The first match on or after `page`, else the first one. */
export function firstFrom(matches: readonly Match[], page: number): number {
  if (!matches.length) return -1;
  const i = matches.findIndex((m) => m.page >= page);
  return i < 0 ? 0 : i;
}

/** The parts of items covered by `[start, end)`: item index and the range within its text. */
export function itemRanges(pt: PageText, start: number, end: number): { item: number; from: number; to: number }[] {
  const out: { item: number; from: number; to: number }[] = [];
  for (let k = 0; k < pt.starts.length; k++) {
    const s = pt.starts[k];
    const e = s + pt.lens[k];
    if (e <= start) continue;
    if (s >= end) break;
    const from = Math.max(start, s) - s;
    const to = Math.min(end, e) - s;
    if (to > from) out.push({ item: k, from, to });
  }
  return out;
}
