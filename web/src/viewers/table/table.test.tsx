import { fireEvent, render, waitFor } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Entry } from '../../api/types';
import { synthEntry } from '../../viewer/kind';
import { clearPreloads } from '../../viewer/preload';
import type { ViewerProps } from '../types';
import TableViewer from '.';
import { TABLE_MAX, delimiterFor, detectHeader, filterRows, parseTable, searchText, sortRows } from './parse';

function props(name: string, size = 100): ViewerProps {
  const entry: Entry = { ...synthEntry('/d/' + name), size };
  return { entry, src: '/d/' + name, siblings: [], onEnded() {}, setActions() {} };
}

/** Stubs fetch with one body per URL and records the requests. */
function serve(bodies: Record<string, string>) {
  const calls: { url: string; init?: RequestInit }[] = [];
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      calls.push({ url, init });
      const body = bodies[url];
      return body === undefined ? new Response('nope', { status: 404 }) : new Response(body);
    }),
  );
  return calls;
}

beforeEach(() => {
  clearPreloads();
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1024);
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(720);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const ids = (rows: string[][], idx: number[], col: number) => idx.map((i) => rows[i]![col]);

describe('table parsing', () => {
  it('uses a tab for .tsv and a comma otherwise', () => {
    expect(delimiterFor('a.tsv')).toBe('\t');
    expect(delimiterFor('A.TSV')).toBe('\t');
    expect(delimiterFor('a.csv')).toBe(',');
    const t = parseTable('a\tb,c\n1\t2,3\n', delimiterFor('x.tsv'));
    expect(t.rows).toEqual([
      ['a', 'b,c'],
      ['1', '2,3'],
    ]);
  });

  it('pads ragged rows to the widest one', () => {
    const t = parseTable('a,b,c\n1\n2,3\n4,5,6,7\n', ',');
    expect(t.cols).toBe(4);
    expect(t.ragged).toBe(true);
    expect(t.rows.map((r) => r.length)).toEqual([4, 4, 4, 4]);
    expect(t.rows[1]).toEqual(['1', '', '', '']);
  });

  it('drops the partial last line of a truncated file', () => {
    const t = parseTable('a,b\n1,2\n3,', ',', true);
    expect(t.rows).toEqual([
      ['a', 'b'],
      ['1', '2'],
    ]);
  });

  it('detects a header row', () => {
    expect(detectHeader([['name', 'age'], ['Ana', '31'], ['Jo', '29']])).toBe(true);
    // Numbers in row 0 mean data.
    expect(detectHeader([['1', '2'], ['3', '4']])).toBe(false);
    // A blank or repeated cell means data.
    expect(detectHeader([['a', ''], ['b', 'c']])).toBe(false);
    expect(detectHeader([['x', 'x'], ['y', 'z']])).toBe(false);
    // A value that repeats in its column below means data.
    expect(detectHeader([['red', 'apple'], ['red', 'cherry']])).toBe(false);
  });

  it('sorts numbers as numbers with blanks last, both ways', () => {
    const rows = [['10'], [''], ['9'], ['-2'], ['1,200'], ['  '], ['−5'], ['3.5']];
    const all = rows.map((_, i) => i);
    expect(ids(rows, sortRows(rows, all, 0, 'asc'), 0)).toEqual(['−5', '-2', '3.5', '9', '10', '1,200', '', '  ']);
    expect(ids(rows, sortRows(rows, all, 0, 'desc'), 0)).toEqual(['1,200', '10', '9', '3.5', '-2', '−5', '', '  ']);
  });

  it('puts numbers before text and sorts text naturally', () => {
    const rows = [['b'], ['file10'], ['2'], ['file2'], ['A']];
    expect(ids(rows, sortRows(rows, [0, 1, 2, 3, 4], 0, 'asc'), 0)).toEqual(['2', 'A', 'b', 'file2', 'file10']);
  });

  it('keeps ties in their original order in both directions', () => {
    const rows = [
      ['1', 'a'],
      ['2', 'b'],
      ['1', 'c'],
      ['2', 'd'],
      ['1', 'e'],
    ];
    const all = [0, 1, 2, 3, 4];
    expect(ids(rows, sortRows(rows, all, 0, 'asc'), 1)).toEqual(['a', 'c', 'e', 'b', 'd']);
    expect(ids(rows, sortRows(rows, all, 0, 'desc'), 1)).toEqual(['b', 'd', 'a', 'c', 'e']);
  });

  it('filters on any cell, ignoring case', () => {
    const rows = [
      ['Lisbon', 'PT'],
      ['Porto', 'pt'],
      ['Madrid', 'ES'],
    ];
    const hay = searchText(rows);
    expect(filterRows(hay, [0, 1, 2], 'pt')).toEqual([0, 1]);
    expect(filterRows(hay, [0, 1, 2], 'DRI')).toEqual([2]);
    expect(filterRows(hay, [0, 1, 2], '  ')).toEqual([0, 1, 2]);
    // The join between cells doesn't match across them.
    expect(filterRows(hay, [0, 1, 2], 'bonpt')).toEqual([]);
  });
});

describe('table viewer', () => {
  const CSV = 'name,amount\nAna,10\nJo,\nBea,2\nCid,10\n';

  async function mount(name = 'a.csv', body = CSV, size = body.length) {
    serve({ ['/d/' + name]: body });
    const r = render(() => <TableViewer {...props(name, size)} />);
    await waitFor(() => expect(r.container.querySelector('[data-counts]')).not.toBeNull());
    flush();
    return r;
  }
  const col = (c: HTMLElement, i: number) =>
    [...c.querySelectorAll('tbody tr[data-row]')].map((tr) => tr.querySelectorAll('td')[i + 1]!.textContent);
  const header = (c: HTMLElement) => [...c.querySelectorAll('thead th[data-col] .lbl')].map((th) => th.textContent);

  it('renders a header, row numbers and the counts footer', async () => {
    const { container } = await mount();
    expect(header(container)).toEqual(['name', 'amount']);
    expect(col(container, 0)).toEqual(['Ana', 'Jo', 'Bea', 'Cid']);
    expect([...container.querySelectorAll('tbody td.ix')].map((td) => td.textContent)).toEqual(['1', '2', '3', '4']);
    expect(container.querySelector('[data-counts]')!.textContent).toBe('4 rows · 2 columns');
    // Mostly-number columns align right.
    expect(container.querySelector('th[data-col="1"]')!.className).toBe('r');
  });

  it('cycles a header through ascending, descending and off', async () => {
    const { container } = await mount();
    const btn = () => container.querySelector<HTMLButtonElement>('th[data-col="1"] button')!;
    const sortAttr = () => container.querySelector('th[data-col="1"]')!.getAttribute('aria-sort');
    fireEvent.click(btn());
    flush();
    expect(sortAttr()).toBe('ascending');
    expect(col(container, 0)).toEqual(['Bea', 'Ana', 'Cid', 'Jo']);
    fireEvent.click(btn());
    flush();
    expect(sortAttr()).toBe('descending');
    expect(col(container, 0)).toEqual(['Ana', 'Cid', 'Bea', 'Jo']);
    fireEvent.click(btn());
    flush();
    expect(sortAttr()).toBe('none');
    expect(col(container, 0)).toEqual(['Ana', 'Jo', 'Bea', 'Cid']);
  });

  it('overrides the header guess with the toggle', async () => {
    const { container } = await mount();
    const sw = container.querySelector<HTMLButtonElement>('[data-header-toggle]')!;
    expect(sw.getAttribute('aria-checked')).toBe('true');
    fireEvent.click(sw);
    flush();
    expect(sw.getAttribute('aria-checked')).toBe('false');
    expect(header(container)).toEqual(['Column 1', 'Column 2']);
    expect(col(container, 0)).toEqual(['name', 'Ana', 'Jo', 'Bea', 'Cid']);
    expect(container.querySelector('[data-counts]')!.textContent).toBe('5 rows · 2 columns');
  });

  it('guesses no header for numeric data, and the toggle turns one on', async () => {
    const { container } = await mount('n.csv', '1,2\n3,4\n');
    expect(header(container)).toEqual(['Column 1', 'Column 2']);
    fireEvent.click(container.querySelector('[data-header-toggle]')!);
    flush();
    expect(header(container)).toEqual(['1', '2']);
  });

  it('parses TSV with tabs', async () => {
    const { container } = await mount('t.tsv', 'city\tnote\nLisbon\ta, b\n');
    expect(header(container)).toEqual(['city', 'note']);
    expect(col(container, 1)).toEqual(['a, b']);
    expect(container.textContent).toContain('Tab separated');
  });

  it('filters rows and shows the match count', async () => {
    const { container } = await mount();
    const input = container.querySelector<HTMLInputElement>('[data-filter]')!;
    fireEvent.input(input, { target: { value: 'O' } });
    flush();
    expect(col(container, 0)).toEqual(['Jo']);
    expect(container.querySelector('[data-counts]')!.textContent).toBe('1 of 4 rows · 2 columns');
    fireEvent.input(input, { target: { value: '10' } });
    flush();
    expect(col(container, 0)).toEqual(['Ana', 'Cid']);
  });

  it('pads ragged rows and says so', async () => {
    const { container } = await mount('r.csv', 'a,b,c\n1\n2,3,4\n');
    const rows = [...container.querySelectorAll('tbody tr[data-row]')];
    expect(rows[0]!.querySelectorAll('td').length).toBe(4);
    expect(container.querySelector('.tfoot')!.textContent).toContain('Short rows padded');
  });

  it('renders only the visible rows of a long file', async () => {
    const body = 'id,v\n' + Array.from({ length: 20000 }, (_, i) => `${i},x${i}`).join('\n');
    const { container } = await mount('big.csv', body);
    expect(container.querySelector('[data-counts]')!.textContent).toBe('20,000 rows · 2 columns');
    expect(container.querySelectorAll('tbody tr[data-row]').length).toBeLessThan(100);
  });

  it('reads the first 50 MB of a larger file and shows a notice', async () => {
    const calls = serve({ '/d/huge.csv': 'a,b\n1,2\n3,' });
    const { container } = render(() => <TableViewer {...props('huge.csv', TABLE_MAX + 1000)} />);
    await waitFor(() => expect(container.querySelector('[data-truncated]')).not.toBeNull());
    flush();
    expect((calls[0]!.init?.headers as Record<string, string>).Range).toBe(`bytes=0-${TABLE_MAX - 1}`);
    expect(container.querySelector('[data-truncated]')!.textContent).toContain('Showing the first 50');
    expect(container.querySelector('[data-counts]')!.textContent).toBe('1 row · 2 columns');
  });

  it('shows a load error', async () => {
    serve({});
    const { container } = render(() => <TableViewer {...props('gone.csv')} />);
    await waitFor(() => expect(container.querySelector('[role=alert]')?.textContent).toContain('HTTP 404'));
  });
});
