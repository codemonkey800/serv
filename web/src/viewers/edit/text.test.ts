import { describe, expect, it } from 'vitest';
import { byteLength, decode, encode, toLf } from './text';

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
