import { describe, expect, it } from 'vitest';
import { byteLength, decode, encode, lineAt, lineStart, toLf } from './text';

const bytes = (s: string) => new TextEncoder().encode(s);

describe('decode', () => {
  it('reads plain LF text', () => {
    expect(decode(bytes('a\nb\n'))).toEqual({ ok: true, text: 'a\nb\n', eol: 'lf', bom: false });
  });

  it('treats a file with no line break as LF', () => {
    expect(decode(bytes('abc'))).toEqual({ ok: true, text: 'abc', eol: 'lf', bom: false });
    expect(decode(bytes(''))).toEqual({ ok: true, text: '', eol: 'lf', bom: false });
  });

  it('detects all-CRLF and gives LF text', () => {
    expect(decode(bytes('a\r\nb\r\n'))).toEqual({ ok: true, text: 'a\nb\n', eol: 'crlf', bom: false });
  });

  it('detects mixed endings, including a lone CR', () => {
    expect(decode(bytes('a\r\nb\nc'))).toMatchObject({ ok: true, text: 'a\nb\nc', eol: 'mixed' });
    expect(decode(bytes('a\rb'))).toMatchObject({ ok: true, text: 'a\nb', eol: 'mixed' });
  });

  it('strips and reports a BOM', () => {
    const b = new Uint8Array([0xef, 0xbb, 0xbf, 0x68, 0x69]);
    expect(decode(b)).toEqual({ ok: true, text: 'hi', eol: 'lf', bom: true });
  });

  it('refuses invalid UTF-8', () => {
    expect(decode(new Uint8Array([0x68, 0xff, 0xfe]))).toEqual({ ok: false, reason: 'utf8' });
  });

  it('refuses a NUL byte', () => {
    expect(decode(new Uint8Array([0x68, 0x00, 0x69]))).toEqual({ ok: false, reason: 'nul' });
  });
});

describe('encode', () => {
  it('puts CRLF back', () => {
    expect(encode('a\nb\n', 'crlf', false)).toBe('a\r\nb\r\n');
  });

  it('puts the BOM back', () => {
    expect(encode('hi', 'lf', true)).toBe('﻿hi');
  });

  it('saves mixed endings as LF', () => {
    expect(encode('a\r\nb\rc\n', 'mixed', false)).toBe('a\nb\nc\n');
  });

  it('does not double a CR already in the text when saving CRLF', () => {
    expect(encode('a\r\nb', 'crlf', false)).toBe('a\r\nb');
  });

  it('round-trips CRLF and a BOM byte for byte', () => {
    const src = new Uint8Array([0xef, 0xbb, 0xbf, ...bytes('é\r\nb\r\n')]);
    const d = decode(src);
    if (!d.ok) throw new Error('not text');
    expect(Array.from(new TextEncoder().encode(encode(d.text, d.eol, d.bom)))).toEqual(Array.from(src));
  });
});

describe('helpers', () => {
  it('toLf normalizes CRLF and CR', () => {
    expect(toLf('a\r\nb\rc\nd')).toBe('a\nb\nc\nd');
  });

  it('byteLength counts UTF-8 bytes', () => {
    expect(byteLength('aé€')).toBe(1 + 2 + 3);
  });
});

describe('lineStart', () => {
  const t = 'ab\ncde\nf\ng';

  it('is 0 for line 1', () => {
    expect(lineStart(t, 1)).toBe(0);
  });

  it('finds the start of a middle line', () => {
    expect(lineStart(t, 2)).toBe(3);
    expect(lineStart(t, 3)).toBe(7);
    expect(lineStart(t, 4)).toBe(9);
  });

  it('clamps a line past the end to the last line', () => {
    expect(lineStart(t, 99)).toBe(9);
  });

  it('is 0 for line 0 and negative lines', () => {
    expect(lineStart(t, 0)).toBe(0);
    expect(lineStart(t, -5)).toBe(0);
  });

  it('is 0 for empty text', () => {
    expect(lineStart('', 1)).toBe(0);
    expect(lineStart('', 7)).toBe(0);
  });

  it('works without a final newline and never clamps to the very end after one', () => {
    expect(lineStart('a\nb', 2)).toBe(2);
    expect(lineStart('a\nb\n', 99)).toBe(2);
    expect(lineStart('a\n\n', 99)).toBe(2);
  });
});

describe('lineAt', () => {
  const t = 'ab\ncde\nf\ng';

  it('finds the line holding an offset', () => {
    expect(lineAt(t, 0)).toBe(1);
    expect(lineAt(t, 2)).toBe(1);
    expect(lineAt(t, 3)).toBe(2);
    expect(lineAt(t, 9)).toBe(4);
    expect(lineAt(t, t.length)).toBe(4);
  });

  it('clamps an offset outside the text', () => {
    expect(lineAt(t, -3)).toBe(1);
    expect(lineAt(t, 999)).toBe(4);
  });

  it('handles empty text and a final newline', () => {
    expect(lineAt('', 0)).toBe(1);
    expect(lineAt('a\n', 2)).toBe(2);
  });

  it('round-trips with lineStart', () => {
    for (let n = 1; n <= 4; n++) expect(lineAt(t, lineStart(t, n))).toBe(n);
  });
});
