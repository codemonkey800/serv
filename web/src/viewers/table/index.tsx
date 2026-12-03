import { For, Show } from '@solidjs/web';
import { createEffect, createMemo, createSignal } from 'solid-js';
import { IconChd } from '../../lib/icons';
import { formatSize } from '../../lib/format';
import { createVirtualizer } from '../../lib/virtual';
import type { ViewerProps } from '../types';
import { loadText } from './load';
import {
  TABLE_MAX,
  delimiterFor,
  detectHeader,
  filterRows,
  isNumericColumn,
  parseTable,
  searchText,
  sortRows,
  toNumber,
  type SortDir,
  type Table,
} from './parse';
import './table.css';

/** Body row height, in px. Matches `.tblv td` in table.css. */
export const ROW_H = 36;

interface Sort {
  col: number;
  dir: SortDir;
}

type State =
  | { status: 'loading' }
  | { status: 'error'; message: string }
  | { status: 'ready'; table: Table; truncated: boolean };

const plural = (n: number, one: string, many: string) => `${n.toLocaleString()} ${n === 1 ? one : many}`;

/**
 * CSV and TSV as a virtualized table: sticky header, row numbers, sort by header click, a filter
 * over every cell, and row and column counts in the footer.
 */
export default function TableViewer(props: ViewerProps) {
  let scrollEl: HTMLDivElement | undefined;

  const [state, setState] = createSignal<State>({ status: 'loading' }, { ownedWrite: true });
  const [headerOverride, setHeaderOverride] = createSignal<boolean | null>(null, { ownedWrite: true });
  const [sort, setSort] = createSignal<Sort | null>(null, { ownedWrite: true });
  const [query, setQuery] = createSignal('', { ownedWrite: true });

  const delimiter = () => delimiterFor(props.entry.name);

  let token = 0;
  createEffect(
    () => ({ src: props.src, size: props.entry.size, delim: delimiter() }),
    ({ src, size, delim }) => {
      const my = ++token;
      setState({ status: 'loading' });
      setHeaderOverride(null);
      setSort(null);
      setQuery('');
      loadText(src, size, TABLE_MAX).then(
        ({ text, truncated }) => {
          if (my !== token) return;
          setState({ status: 'ready', table: parseTable(text, delim, truncated), truncated });
        },
        (err: unknown) => {
          if (my !== token) return;
          setState({ status: 'error', message: err instanceof Error ? err.message : String(err) });
        },
      );
    },
  );

  const table = createMemo(() => {
    const s = state();
    return s.status === 'ready' ? s.table : null;
  });
  const rows = () => table()?.rows ?? [];
  const cols = () => table()?.cols ?? 0;
  const guessed = createMemo(() => detectHeader(rows()));
  const hasHeader = () => headerOverride() ?? guessed();
  const start = () => (hasHeader() ? 1 : 0);

  const headers = createMemo(() => {
    const n = cols();
    const head = hasHeader() ? rows()[0] : undefined;
    return Array.from({ length: n }, (_, i) => head?.[i] || `Column ${i + 1}`);
  });
  const numeric = createMemo(() => {
    const r = rows();
    const s = start();
    return Array.from({ length: cols() }, (_, c) => isNumericColumn(r, s, c));
  });
  // Columns keep a width from a sample, so they don't jump as rows scroll in and out.
  const widths = createMemo(() => {
    const r = rows();
    const h = headers();
    return h.map((label, c) => {
      let w = label.length + 2;
      const end = Math.min(r.length, 1000);
      for (let i = 0; i < end; i++) w = Math.max(w, r[i]![c]!.length);
      return Math.min(Math.max(w, 3), 40);
    });
  });

  const haystack = createMemo(() => searchText(rows()));
  const body = createMemo(() => {
    const n = rows().length;
    const out: number[] = [];
    for (let i = start(); i < n; i++) out.push(i);
    return out;
  });
  const filtered = createMemo(() => filterRows(haystack(), body(), query()));
  const view = createMemo(() => {
    const s = sort();
    return s && s.col < cols() ? sortRows(rows(), filtered(), s.col, s.dir) : filtered();
  });

  const cycleSort = (col: number) => {
    const s = sort();
    if (!s || s.col !== col) setSort({ col, dir: 'asc' });
    else if (s.dir === 'asc') setSort({ col, dir: 'desc' });
    else setSort(null);
  };

  const v = createVirtualizer(() => ({
    count: view().length,
    getScrollElement: () => scrollEl ?? null,
    estimateSize: () => ROW_H,
    overscan: 12,
    initialRect: { width: 1024, height: 720 },
  }));
  const padTop = () => v.items()[0]?.start ?? 0;
  const padBottom = () => {
    const it = v.items();
    const last = it[it.length - 1];
    return last ? Math.max(0, v.totalSize() - last.end) : 0;
  };

  const counts = () => {
    const total = body().length;
    const shown = view().length;
    const c = plural(cols(), 'column', 'columns');
    return shown === total ? `${plural(total, 'row', 'rows')} · ${c}` : `${shown.toLocaleString()} of ${plural(total, 'row', 'rows')} · ${c}`;
  };

  const onFilterKey = (e: KeyboardEvent) => {
    if (e.key === 'Escape' && query()) {
      e.stopPropagation();
      setQuery('');
    }
  };

  return (
    <div class="tblv" data-viewer="table">
      <div class="dtool">
        <input
          class="inp"
          type="search"
          placeholder="Filter rows"
          aria-label="Filter rows"
          value={query()}
          onInput={(e) => setQuery(e.currentTarget.value)}
          onKeyDown={onFilterKey}
          data-filter
        />
        <span class="sp" />
        <span class="meta hide-sm">{delimiter() === '\t' ? 'Tab separated' : 'Comma separated'}</span>
        <button
          class="sw"
          role="switch"
          aria-checked={hasHeader() ? 'true' : 'false'}
          title="Treat the first row as column names"
          onClick={() => setHeaderOverride(!hasHeader())}
          data-header-toggle
        >
          <i />
          <span>Header row</span>
        </button>
      </div>
      <Show when={state().status === 'ready' && (state() as { truncated: boolean }).truncated}>
        <div class="tnote" role="note" data-truncated>
          This file is {formatSize(props.entry.size)}. Showing the first {formatSize(TABLE_MAX)}.
        </div>
      </Show>
      <Show when={state().status === 'error'}>
        <div class="tmsg" role="alert">
          {(state() as { message: string }).message}
        </div>
      </Show>
      <Show when={state().status === 'loading'}>
        <div class="tmsg">Loading…</div>
      </Show>
      <Show when={table()}>
        <div class="tbl" ref={(el) => (scrollEl = el)}>
          <table>
            <thead>
              <tr>
                <th class="ix">
                  <span>#</span>
                </th>
                <For each={headers()} keyed={false}>
                  {(label, i) => {
                    const dir = () => (sort()?.col === i ? sort()!.dir : null);
                    return (
                      <th
                        class={numeric()[i] ? 'r' : ''}
                        aria-sort={dir() === 'asc' ? 'ascending' : dir() === 'desc' ? 'descending' : 'none'}
                        style={{ 'min-width': `calc(${widths()[i]}ch + 28px)` }}
                        data-col={i}
                      >
                        <button onClick={() => cycleSort(i)}>
                          <span class="lbl">{label()}</span>
                          <Show when={dir()}>{(d) => <IconChd class={d() === 'asc' ? 'up' : 'down'} />}</Show>
                        </button>
                      </th>
                    );
                  }}
                </For>
              </tr>
            </thead>
            <tbody>
              <tr class="pad" aria-hidden="true">
                <td colspan={cols() + 1} style={{ height: `${padTop()}px` }} />
              </tr>
              <For each={v.items()} keyed={(it) => it.key}>
                {(item) => {
                  const ri = () => view()[item().index];
                  return (
                    <Show when={ri() !== undefined}>
                      <tr data-row={ri()}>
                        <td class="ix">{item().index + 1}</td>
                        <For each={rows()[ri()!]} keyed={false}>
                          {(cell, c) => {
                            const num = () => numeric()[c] ?? false;
                            const neg = () => num() && (toNumber(cell()) ?? 0) < 0;
                            return (
                              <td class={num() ? (neg() ? 'r neg' : 'r') : undefined} title={cell().length > 40 ? cell() : undefined}>
                                {cell()}
                              </td>
                            );
                          }}
                        </For>
                      </tr>
                    </Show>
                  );
                }}
              </For>
              <tr class="pad" aria-hidden="true">
                <td colspan={cols() + 1} style={{ height: `${padBottom()}px` }} />
              </tr>
            </tbody>
          </table>
          <Show when={view().length === 0}>
            <div class="tmsg">{query() ? 'No rows match the filter.' : 'This file has no rows.'}</div>
          </Show>
        </div>
        <div class="tfoot">
          <span data-counts>{counts()}</span>
          <Show when={table()!.ragged}>
            <span class="meta">Short rows padded</span>
          </Show>
        </div>
      </Show>
    </div>
  );
}
