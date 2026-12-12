// Decoding and encoding for the editor: UTF-8 text with its line endings and BOM kept (D23).

export type Eol = 'lf' | 'crlf' | 'mixed';

export type Decoded = { ok: true; text: string; eol: Eol; bom: boolean } | { ok: false; reason: 'utf8' | 'nul' };

const BOM = '﻿';

/** Counts each kind of line ending: `\r\n`, a lone `\n` and a lone `\r`. */
function countEndings(s: string): { crlf: number; lf: number; cr: number } {
  let crlf = 0;
  let lf = 0;
  let cr = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c === 13) {
      if (s.charCodeAt(i + 1) === 10) {
        crlf++;
        i++;
      } else cr++;
    } else if (c === 10) lf++;
  }
  return { crlf, lf, cr };
}

/** Normalizes every line ending to `\n`, as a `<textarea>` does. */
export function toLf(s: string): string {
  return s.replace(/\r\n?/g, '\n');
}

/**
 * Decodes a file for editing. Invalid UTF-8 or a NUL byte is "not text". The text comes back
 * with `\n` line endings and no BOM; `eol` and `bom` say what to put back on save.
 */
export function decode(bytes: Uint8Array): Decoded {
  if (bytes.includes(0)) return { ok: false, reason: 'nul' };
  let raw: string;
  try {
    raw = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    return { ok: false, reason: 'utf8' };
  }
  const bom = raw.startsWith(BOM);
  if (bom) raw = raw.slice(1);
  const { crlf, lf, cr } = countEndings(raw);
  let eol: Eol = 'lf';
  if (cr > 0 || (crlf > 0 && lf > 0)) eol = 'mixed';
  else if (crlf > 0) eol = 'crlf';
  return { ok: true, text: toLf(raw), eol, bom };
}

/** Puts the line endings and BOM back. `mixed` is saved as LF. */
export function encode(text: string, eol: Eol, bom: boolean): string {
  let out = toLf(text);
  if (eol === 'crlf') out = out.replace(/\n/g, '\r\n');
  return bom ? BOM + out : out;
}

/** The UTF-8 size of `s` in bytes. */
export function byteLength(s: string): number {
  return new TextEncoder().encode(s).length;
}

/**
 * The offset where 1-based `line` starts. A line below 1 is the first line; one past the end is the
 * last line. A final line break does not open a line of its own, so a clamp never lands at the very end.
 */
export function lineStart(text: string, line: number): number {
  let start = 0;
  for (let n = 1; n < line; n++) {
    const nl = text.indexOf('\n', start);
    if (nl < 0 || nl + 1 >= text.length) break;
    start = nl + 1;
  }
  return start;
}

/** The 1-based line holding `offset` (counted in `\n`-separated text). */
export function lineAt(text: string, offset: number): number {
  const end = Math.max(0, Math.min(offset, text.length));
  let line = 1;
  for (let i = text.indexOf('\n'); i >= 0 && i < end; i = text.indexOf('\n', i + 1)) line++;
  return line;
}
