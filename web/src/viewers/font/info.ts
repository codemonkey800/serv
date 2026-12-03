// Font file facts the viewer shows: the format from the extension, and the family, style and
// glyph count read from the `name` and `maxp` tables of TrueType, OpenType and WOFF files.
// WOFF2 tables are Brotli-compressed, so those fall back to the file name.

export interface FontInfo {
  family?: string;
  style?: string;
  glyphs?: number;
}

const FORMATS: Record<string, string> = { ttf: 'TTF', otf: 'OTF', woff: 'WOFF', woff2: 'WOFF2' };

/** `WOFF2` for `a.woff2`; the upper-cased extension otherwise, or `Font` without one. */
export function fontFormat(name: string): string {
  const dot = name.lastIndexOf('.');
  const ext = dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
  return FORMATS[ext] ?? (ext ? ext.toUpperCase() : 'Font');
}

/** The file name without its extension: the family shown when the font doesn't name one. */
export function baseName(name: string): string {
  const dot = name.lastIndexOf('.');
  return dot > 0 ? name.slice(0, dot) : name;
}

type Table = { tag: string; offset: number; length: number; compLength: number };
type Bytes = Uint8Array<ArrayBuffer>;

const tag = (v: DataView, at: number) =>
  String.fromCharCode(v.getUint8(at), v.getUint8(at + 1), v.getUint8(at + 2), v.getUint8(at + 3));

function sfntTables(v: DataView): Table[] {
  const n = v.getUint16(4);
  const out: Table[] = [];
  for (let i = 0; i < n; i++) {
    const at = 12 + i * 16;
    const length = v.getUint32(at + 12);
    out.push({ tag: tag(v, at), offset: v.getUint32(at + 8), length, compLength: length });
  }
  return out;
}

function woffTables(v: DataView): Table[] {
  const n = v.getUint16(12);
  const out: Table[] = [];
  for (let i = 0; i < n; i++) {
    const at = 44 + i * 20;
    out.push({
      tag: tag(v, at),
      offset: v.getUint32(at + 4),
      compLength: v.getUint32(at + 8),
      length: v.getUint32(at + 12),
    });
  }
  return out;
}

async function inflate(data: Bytes): Promise<Bytes | null> {
  if (typeof DecompressionStream !== 'function') return null;
  try {
    const stream = new Blob([data]).stream().pipeThrough(new DecompressionStream('deflate'));
    return new Uint8Array(await new Response(stream).arrayBuffer());
  } catch {
    return null;
  }
}

async function tableBytes(buf: ArrayBuffer, t: Table | undefined): Promise<DataView | null> {
  if (!t || t.offset + t.compLength > buf.byteLength) return null;
  const raw = new Uint8Array(buf, t.offset, t.compLength);
  if (t.compLength === t.length) return new DataView(buf, t.offset, t.length);
  const out = await inflate(raw);
  return out && out.byteLength >= t.length ? new DataView(out.buffer, out.byteOffset, t.length) : null;
}

function utf16be(v: DataView, at: number, len: number): string {
  let s = '';
  for (let i = 0; i + 1 < len; i += 2) s += String.fromCharCode(v.getUint16(at + i));
  return s;
}

function latin1(v: DataView, at: number, len: number): string {
  let s = '';
  for (let i = 0; i < len; i++) s += String.fromCharCode(v.getUint8(at + i));
  return s;
}

/** The best string for each name ID: Windows US English first, then any Unicode, then Mac Roman. */
function names(v: DataView): Map<number, string> {
  const count = v.getUint16(2);
  const strings = v.getUint16(4);
  const best = new Map<number, { rank: number; s: string }>();
  for (let i = 0; i < count; i++) {
    const at = 6 + i * 12;
    if (at + 12 > v.byteLength) break;
    const platform = v.getUint16(at);
    const lang = v.getUint16(at + 4);
    const id = v.getUint16(at + 6);
    const len = v.getUint16(at + 8);
    const off = strings + v.getUint16(at + 10);
    if (off + len > v.byteLength) continue;
    let rank: number;
    let s: string;
    if (platform === 3) {
      rank = lang === 0x409 ? 0 : 1;
      s = utf16be(v, off, len);
    } else if (platform === 0) {
      rank = 2;
      s = utf16be(v, off, len);
    } else if (platform === 1) {
      rank = 3;
      s = latin1(v, off, len);
    } else continue;
    s = s.trim();
    const cur = best.get(id);
    if (s && (!cur || rank < cur.rank)) best.set(id, { rank, s });
  }
  return new Map([...best].map(([k, x]) => [k, x.s]));
}

/** Family, style and glyph count from a font file's bytes. Anything unreadable is left out. */
export async function readFontInfo(buf: ArrayBuffer): Promise<FontInfo> {
  if (buf.byteLength < 12) return {};
  const v = new DataView(buf);
  const sig = tag(v, 0);
  let tables: Table[];
  try {
    if (sig === 'wOFF' && buf.byteLength >= 44) tables = woffTables(v);
    else if (sig === '\0\x01\0\0' || sig === 'OTTO' || sig === 'true') tables = sfntTables(v);
    else return {};
  } catch {
    return {};
  }
  const find = (t: string) => tables.find((x) => x.tag === t);
  const info: FontInfo = {};
  try {
    const name = await tableBytes(buf, find('name'));
    if (name) {
      const n = names(name);
      info.family = n.get(16) ?? n.get(1);
      info.style = n.get(17) ?? n.get(2);
    }
  } catch {
    // a malformed name table: the file name stands in
  }
  try {
    const maxp = await tableBytes(buf, find('maxp'));
    if (maxp && maxp.byteLength >= 6) info.glyphs = maxp.getUint16(4);
  } catch {
    // no glyph count
  }
  return info;
}
