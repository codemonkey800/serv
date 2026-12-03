/**
 * Removes `//` and `/* *\/` comments and trailing commas outside strings. Each removed character
 * becomes a space (newlines stay), so offsets, lines and columns still match the original text.
 */
export function stripJsonc(text: string): string {
  const out = text.split('');
  const n = text.length;
  let i = 0;
  // Index of the last comma seen outside a string, if only whitespace and comments followed it.
  let comma = -1;
  while (i < n) {
    const ch = text[i]!;
    if (ch === '"') {
      comma = -1;
      i++;
      while (i < n && text[i] !== '"') {
        if (text[i] === '\\') i++;
        i++;
      }
      i++;
    } else if (ch === '/' && text[i + 1] === '/') {
      while (i < n && text[i] !== '\n') out[i++] = ' ';
    } else if (ch === '/' && text[i + 1] === '*') {
      out[i++] = ' ';
      out[i++] = ' ';
      while (i < n && !(text[i] === '*' && text[i + 1] === '/')) {
        if (text[i] !== '\n' && text[i] !== '\r') out[i] = ' ';
        i++;
      }
      if (i < n) {
        out[i++] = ' ';
        out[i++] = ' ';
      }
    } else if (ch === ',') {
      comma = i++;
    } else if (ch === '}' || ch === ']') {
      if (comma >= 0) out[comma] = ' ';
      comma = -1;
      i++;
    } else {
      if (!/\s/.test(ch)) comma = -1;
      i++;
    }
  }
  return out.join('');
}

export interface JsonError {
  message: string;
  /** Character offset into the text. */
  offset: number;
  /** 1-based. */
  line: number;
  /** 1-based. */
  column: number;
}

export type ParseResult = { ok: true; value: unknown } | { ok: false; error: JsonError };

/** 1-based line and column of an offset. */
export function lineCol(text: string, offset: number): { line: number; column: number } {
  let line = 1;
  let last = -1;
  for (let i = 0; i < offset && i < text.length; i++) {
    if (text.charCodeAt(i) === 10) {
      line++;
      last = i;
    }
  }
  return { line, column: offset - last };
}

class Fail extends Error {
  constructor(
    message: string,
    readonly at: number,
  ) {
    super(message);
  }
}

/**
 * Scans `text` as strict JSON and throws a `Fail` at the first error. Only called after
 * JSON.parse fails, because browsers disagree on whether and how they report the position.
 */
function locate(text: string): never {
  const n = text.length;
  let i = 0;
  const show = (c: string | undefined) => (c === undefined ? 'end of input' : `'${c}'`);
  const ws = () => {
    while (i < n && (text[i] === ' ' || text[i] === '\t' || text[i] === '\n' || text[i] === '\r')) i++;
  };
  const unexpected = (what?: string): never => {
    if (i >= n) throw new Fail('Unexpected end of input', i);
    throw new Fail(what ?? `Unexpected ${show(text[i])}`, i);
  };
  const str = () => {
    i++;
    while (i < n) {
      const c = text.charCodeAt(i);
      if (c === 34) {
        i++;
        return;
      }
      if (c < 0x20) unexpected('Unescaped control character in string');
      if (c === 92) {
        const e = text[i + 1];
        if (e === 'u') {
          if (!/^[0-9a-fA-F]{4}$/.test(text.slice(i + 2, i + 6))) {
            i += 2;
            unexpected('Bad \\u escape in string');
          }
          i += 6;
          continue;
        }
        if (e === undefined || !'"\\/bfnrt'.includes(e)) {
          i++;
          unexpected('Bad escape in string');
        }
        i += 2;
        continue;
      }
      i++;
    }
    unexpected('Unterminated string');
  };
  const num = () => {
    const m = /^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(text.slice(i, i + 400));
    if (!m || m[0] === '-' || m[0] === '') unexpected();
    i += m![0].length;
  };
  const value = (): void => {
    ws();
    const c = text[i];
    if (c === '{') {
      i++;
      ws();
      if (text[i] === '}') {
        i++;
        return;
      }
      for (;;) {
        ws();
        if (text[i] !== '"') unexpected(i < n ? `Expected a property name, found ${show(text[i])}` : undefined);
        str();
        ws();
        if (text[i] !== ':') unexpected(i < n ? `Expected ':', found ${show(text[i])}` : undefined);
        i++;
        value();
        ws();
        if (text[i] === ',') {
          i++;
          continue;
        }
        if (text[i] === '}') {
          i++;
          return;
        }
        unexpected(i < n ? `Expected ',' or '}', found ${show(text[i])}` : undefined);
      }
    } else if (c === '[') {
      i++;
      ws();
      if (text[i] === ']') {
        i++;
        return;
      }
      for (;;) {
        value();
        ws();
        if (text[i] === ',') {
          i++;
          continue;
        }
        if (text[i] === ']') {
          i++;
          return;
        }
        unexpected(i < n ? `Expected ',' or ']', found ${show(text[i])}` : undefined);
      }
    } else if (c === '"') str();
    else if (c === '-' || (c !== undefined && c >= '0' && c <= '9')) num();
    else if (text.startsWith('true', i)) i += 4;
    else if (text.startsWith('false', i)) i += 5;
    else if (text.startsWith('null', i)) i += 4;
    else unexpected();
  };
  value();
  ws();
  if (i < n) unexpected(`Unexpected ${show(text[i])} after the end of the value`);
  // JSON.parse failed, yet the scan passed: report the whole text.
  throw new Fail('Invalid JSON', 0);
}

/** Parses JSON, JSONC or GeoJSON. Comments and trailing commas are allowed in all three. */
export function parseJson(text: string): ParseResult {
  if (text.charCodeAt(0) === 0xfeff) text = ' ' + text.slice(1);
  // Plain JSON skips the strip pass, which costs a lot on large files.
  try {
    return { ok: true, value: JSON.parse(text) };
  } catch {
    // maybe comments or trailing commas
  }
  const clean = stripJsonc(text);
  try {
    return { ok: true, value: JSON.parse(clean) };
  } catch (e) {
    let message = e instanceof Error ? e.message : String(e);
    let offset = 0;
    try {
      locate(clean);
    } catch (f) {
      if (f instanceof Fail) {
        message = f.message;
        offset = f.at;
      }
    }
    return { ok: false, error: { message, offset, ...lineCol(text, offset) } };
  }
}
