import { fireEvent, render, waitFor } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry } from '../../api/types';
import { synthEntry } from '../../viewer/kind';
import { clearPreloads } from '../../viewer/preload';
import type { ViewerProps } from '../types';
import JsonViewer from '.';
import { lineCol, parseJson, stripJsonc } from './parse';
import { Kind, buildTree, collapseAll, openAll, openToDepth, pathOf, visibleNodes } from './tree';

function props(name: string, size = 100): ViewerProps {
  const entry: Entry = { ...synthEntry('/d/' + name), size };
  return { entry, src: '/d/' + name, siblings: [], onEnded() {}, setActions() {} };
}

function serve(bodies: Record<string, string>) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) => {
      const body = bodies[String(input)];
      return body === undefined ? new Response('nope', { status: 404 }) : new Response(body);
    }),
  );
}

let writeText: ReturnType<typeof vi.fn>;
beforeEach(() => {
  clearPreloads();
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1024);
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(720);
  writeText = vi.fn(() => Promise.resolve());
  Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('json parsing', () => {
  it('strips comments and trailing commas outside strings', () => {
    const src = '{\n  // note\n  "a": "x // not a comment", /* block\n */ "b": [1, 2,],\n  "c": "/* kept */",\n}';
    const res = parseJson(src);
    expect(res).toEqual({ ok: true, value: { a: 'x // not a comment', b: [1, 2], c: '/* kept */' } });
    // Offsets are kept: the stripped text is as long, with the same newlines.
    const out = stripJsonc(src);
    expect(out.length).toBe(src.length);
    expect(out.split('\n').length).toBe(src.split('\n').length);
  });

  it('allows a trailing comma before a comment and a close', () => {
    expect(parseJson('[1, 2, // end\n]')).toEqual({ ok: true, value: [1, 2] });
    expect(parseJson('{"a": "\\"}", }')).toEqual({ ok: true, value: { a: '"}' } });
  });

  it('reports the line and column of an error', () => {
    const res = parseJson('{\n  "a": 1,\n  "b" 2\n}');
    expect(res.ok).toBe(false);
    if (res.ok) return;
    expect(res.error.line).toBe(3);
    expect(res.error.column).toBe(7);
    expect(res.error.message).toBe("Expected ':', found '2'");
  });

  it('reports errors after comments at their original position', () => {
    const res = parseJson('// header\n[1, 2 3]');
    if (res.ok) throw new Error('should fail');
    expect([res.error.line, res.error.column]).toEqual([2, 7]);
    const end = parseJson('{"a": [1, 2');
    if (end.ok) throw new Error('should fail');
    expect(end.error.message).toBe('Unexpected end of input');
    expect([end.error.line, end.error.column]).toEqual([1, 12]);
  });

  it('computes 1-based lines and columns', () => {
    expect(lineCol('ab\ncd', 0)).toEqual({ line: 1, column: 1 });
    expect(lineCol('ab\ncd', 4)).toEqual({ line: 2, column: 2 });
  });
});

describe('json tree model', () => {
  const doc = { name: 'x', items: [{ name: 'a' }, { name: 'b', 'odd key': [1] }], meta: { deep: { deeper: true } } };

  it('opens containers above depth 2 by default', () => {
    const t = buildTree(doc);
    const open = openToDepth(t);
    for (let i = 0; i < t.size; i++) {
      if (t.kind[i] === Kind.Object || t.kind[i] === Kind.Array) expect(!!open[i]).toBe(t.depth[i]! < 2);
    }
  });

  it('builds JSONPath-style paths', () => {
    const t = buildTree(doc);
    const find = (key: string | number, depth: number, nth = 0) =>
      t.key.map((k, i) => (k === key && t.depth[i] === depth ? i : -1)).filter((i) => i >= 0)[nth]!;
    expect(pathOf(t, 0)).toBe('$');
    expect(pathOf(t, find('name', 3, 1))).toBe('$.items[1].name');
    expect(pathOf(t, find(0, 4))).toBe('$.items[1]["odd key"][0]');
    expect(pathOf(t, find('deeper', 3))).toBe('$.meta.deep.deeper');
  });

  it('hides closed subtrees and their close rows', () => {
    const t = buildTree({ a: [1, 2], b: 3 });
    // root, a, 1, 2, ], b, }
    expect(visibleNodes(t, openAll(t)).length).toBe(7);
    // root, a (closed), b, }
    expect(visibleNodes(t, collapseAll(t)).length).toBe(4);
  });
});

describe('json viewer', () => {
  const DOC = JSON.stringify({ name: 'Lisbon', stops: [{ name: 'Alfama', nights: 4, coords: [38.7, -9.1] }], ok: true, none: null });

  async function mount(name = 'a.json', body = DOC) {
    serve({ ['/d/' + name]: body });
    const r = render(() => <JsonViewer {...props(name, body.length)} />);
    await waitFor(() => expect(r.container.querySelector('[role=tree], [data-error]')).not.toBeNull());
    flush();
    return r;
  }
  const rows = (c: HTMLElement) => [...c.querySelectorAll<HTMLElement>('[role=treeitem]')];
  const text = (c: HTMLElement) => rows(c).map((r) => r.textContent!.replace(/\s+/g, ' ').trim());

  it('shows the tree open to depth 2 with type-colored values and counts', async () => {
    const { container } = await mount();
    expect(text(container)).toEqual([
      '{',
      '"name": "Lisbon"',
      '"stops": [',
      '0: {3 keys }',
      ']',
      '"ok": true',
      '"none": null',
      '}',
    ]);
    expect(container.querySelector('.str')!.textContent).toBe('"Lisbon"');
    expect(container.querySelector('.bool')!.textContent).toBe('true');
    expect(container.querySelector('.nul')!.textContent).toBe('null');
    expect(container.querySelector('[data-count]')!.textContent).toBe('3 keys }');
  });

  it('toggles a node on click, and expands and collapses all', async () => {
    const { container } = await mount();
    const stop0 = () => rows(container).find((r) => r.textContent!.startsWith('0'))!;
    fireEvent.click(stop0());
    flush();
    expect(stop0().getAttribute('aria-expanded')).toBe('true');
    expect(text(container)).toContain('"nights": 4');

    fireEvent.click(container.querySelector('[data-collapse-all]')!);
    flush();
    expect(text(container)).toEqual(['{', '"name": "Lisbon"', '"stops": [1 item ]', '"ok": true', '"none": null', '}']);

    fireEvent.click(container.querySelector('[data-expand-all]')!);
    flush();
    expect(text(container)).toContain('1: -9.1');
    expect(rows(container).length).toBe(15);
  });

  it('copies the path when a key is clicked', async () => {
    const { container } = await mount();
    fireEvent.click(container.querySelector('[data-expand-all]')!);
    flush();
    const nights = rows(container).find((r) => r.textContent!.startsWith('"nights"'))!;
    fireEvent.click(nights.querySelector('[data-key]')!);
    flush();
    expect(writeText).toHaveBeenCalledWith('$.stops[0].nights');
    expect(container.querySelector('[data-path]')!.textContent).toBe('$.stops[0].nights');
    // Clicking a container's key copies without toggling it.
    const stops = rows(container).find((r) => r.textContent!.startsWith('"stops"'))!;
    fireEvent.click(stops.querySelector('[data-key]')!);
    flush();
    expect(writeText).toHaveBeenLastCalledWith('$.stops');
    expect(stops.getAttribute('aria-expanded')).toBe('true');
  });

  it('shows the pretty-printed text in raw mode', async () => {
    const { container } = await mount();
    fireEvent.click(container.querySelector('[data-raw]')!);
    flush();
    expect(container.querySelector('[role=tree]')).toBeNull();
    const lines = [...container.querySelectorAll('[data-pretty] [data-line]')].map((l) => l.textContent);
    expect(lines).toEqual(JSON.stringify(JSON.parse(DOC), null, 2).split('\n'));
    fireEvent.click(container.querySelector('[data-raw]')!);
    flush();
    expect(container.querySelector('[role=tree]')).not.toBeNull();
  });

  it('parses jsonc', async () => {
    const { container } = await mount('c.jsonc', '{\n  // comment\n  "a": 1, /* x */\n}');
    expect(text(container)).toEqual(['{', '"a": 1', '}']);
  });

  it('shows a parse error with its position and the raw text', async () => {
    const body = '{\n  "a": 1\n  "b": 2\n}';
    const { container } = await mount('bad.json', body);
    expect(container.querySelector('[data-error]')!.textContent).toContain("Expected ',' or '}', found '\"' at line 3, column 3.");
    const lines = [...container.querySelectorAll('[data-raw-text] [data-line]')].map((l) => l.textContent);
    expect(lines).toEqual(body.split('\n'));
  });

  it('virtualizes a 100k-node document', async () => {
    const doc = Array.from({ length: 25000 }, (_, i) => ({ id: i, name: `n${i}`, ok: i % 2 === 0 }));
    const body = JSON.stringify(doc);
    expect(buildTree(doc).size).toBeGreaterThan(100000);
    const { container } = await mount('big.json', body);
    // Depth 2: the root array and each item row, items closed.
    expect(rows(container).length).toBeLessThan(80);
    fireEvent.click(container.querySelector('[data-expand-all]')!);
    flush();
    const tin = container.querySelector<HTMLElement>('.tin')!;
    expect(parseInt(tin.style.height)).toBeGreaterThan(100000 * 24);
    expect(rows(container).length).toBeLessThan(80);
  });

  it('virtualizes the raw view of a large document', async () => {
    const doc = Array.from({ length: 25000 }, (_, i) => ({ id: i, name: `n${i}` }));
    const { container } = await mount('big.json', JSON.stringify(doc));
    fireEvent.click(container.querySelector('[data-raw]')!);
    flush();
    const pretty = container.querySelector('[data-pretty]')!;
    const total = JSON.stringify(doc, null, 2).split('\n').length;
    expect(total).toBeGreaterThan(100000);
    expect(parseInt(pretty.querySelector<HTMLElement>('.rin')!.style.height)).toBeGreaterThanOrEqual(total * 24);
    const shown = pretty.querySelectorAll('[data-line]');
    expect(shown.length).toBeGreaterThan(0);
    expect(shown.length).toBeLessThan(80);
    expect(shown[0]!.textContent).toBe('[');
  });

  it('virtualizes the raw text of a large invalid document', async () => {
    const body = '[\n' + Array.from({ length: 50000 }, (_, i) => `  ${i},`).join('\n') + '\n';
    const { container } = await mount('bad.json', body);
    const shown = container.querySelectorAll('[data-raw-text] [data-line]');
    expect(shown.length).toBeGreaterThan(0);
    expect(shown.length).toBeLessThan(80);
  });

  it('follows the new tree element scroll after toggling Raw off', async () => {
    const doc = Array.from({ length: 25000 }, (_, i) => ({ id: i, name: `n${i}`, ok: i % 2 === 0 }));
    const { container } = await mount('big.json', JSON.stringify(doc));
    fireEvent.click(container.querySelector('[data-expand-all]')!);
    flush();
    fireEvent.click(container.querySelector('[data-raw]')!);
    flush();
    fireEvent.click(container.querySelector('[data-raw]')!);
    flush();
    const tree = container.querySelector<HTMLElement>('[role=tree]')!;
    Object.defineProperty(tree, 'scrollTop', { value: 3000 * 24, configurable: true });
    fireEvent.scroll(tree);
    flush();
    const nodes = rows(container).map((r) => Number(r.dataset.node));
    expect(nodes.length).toBeGreaterThan(0);
    expect(nodes.length).toBeLessThan(80);
    expect(Math.min(...nodes)).toBeGreaterThan(2900);
  });
});
