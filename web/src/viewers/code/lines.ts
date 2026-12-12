/** Files over either limit skip highlighting and render plain, virtualized lines. The editor drops its overlay at the same limits. */
export const PLAIN_BYTES = 1024 * 1024;
export const PLAIN_LINES = 20_000;

/** A 1-based, inclusive line range from a `#L10` or `#L10-20` hash. */
export interface LineRange {
  start: number;
  end: number;
}

/** Parses `#L10` or `#L10-20` (also `#L10-L20`). Reversed ranges are put in order. */
export function parseLineHash(hash: string): LineRange | null {
  const m = /^#?L(\d+)(?:-L?(\d+))?$/i.exec(hash);
  if (!m) return null;
  const a = Number(m[1]);
  const b = m[2] ? Number(m[2]) : a;
  if (a < 1 || b < 1) return null;
  return { start: Math.min(a, b), end: Math.max(a, b) };
}

/** `#L10` for a single line, `#L10-20` for a range. */
export function lineHash(r: LineRange): string {
  return r.start === r.end ? `#L${r.start}` : `#L${r.start}-${r.end}`;
}

/**
 * The range after a click on line `n`. A plain click selects that line. Shift-click extends from
 * `anchor`, the last plainly clicked line, or the current range's start.
 */
export function clickRange(n: number, shift: boolean, anchor: number | null): LineRange {
  if (!shift || anchor == null) return { start: n, end: n };
  return { start: Math.min(anchor, n), end: Math.max(anchor, n) };
}

/** Replaces the URL's hash without a history entry or a hashchange event. */
export function writeLineHash(r: LineRange) {
  history.replaceState(history.state, '', lineHash(r));
}

/** Splits text into lines. A final newline doesn't add an empty last line. */
export function splitLines(text: string): string[] {
  const lines = text.split(/\r?\n/);
  if (lines.length > 1 && lines[lines.length - 1] === '') lines.pop();
  return lines;
}

/**
 * The editor's line for viewer line `line`. The viewer numbers rows by `splitLines` (`\n` and `\r\n`),
 * the editor's text has every lone `\r` as a line break too, so each one in the rows above counts.
 */
export function editorLine(lines: string[], line: number): number {
  let n = line;
  for (let i = 0; i < line - 1 && i < lines.length; i++) {
    for (const c of lines[i]) if (c === '\r') n++;
  }
  return n;
}
