import { For, Show } from '@solidjs/web';
import { createSignal, onCleanup } from 'solid-js';
import type { Entry } from '../api/types';
import { formatSize } from '../lib/format';
import { Icon } from '../lib/icons';
import { ab } from './shared';
import {
  DEFAULT_DIR,
  browserOrder,
  filterChips,
  setFilter,
  setShowHidden,
  setSort,
  setView,
  showHidden,
  view,
  type FilterId,
  type SortDir,
  type SortKey,
} from './order';

const KEY_LABEL: Record<SortKey, string> = { name: 'Name', size: 'Size', mtime: 'Modified', kind: 'Kind' };
const DIR_LABEL: Record<SortKey, Record<SortDir, string>> = {
  name: { asc: 'A to Z', desc: 'Z to A' },
  size: { asc: 'Smallest first', desc: 'Largest first' },
  mtime: { asc: 'Oldest first', desc: 'Newest first' },
  kind: { asc: 'A to Z', desc: 'Z to A' },
};

function SortMenu() {
  const [open, setOpen] = createSignal(false);
  let root: HTMLDivElement | undefined;
  const onDoc = (e: Event) => {
    if (root && !root.contains(e.target as Node)) setOpen(false);
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === 'Escape') setOpen(false);
  };
  document.addEventListener('pointerdown', onDoc);
  document.addEventListener('keydown', onKey, true);
  onCleanup(() => {
    document.removeEventListener('pointerdown', onDoc);
    document.removeEventListener('keydown', onKey, true);
  });
  const s = () => browserOrder().sort;
  const pick = (key: SortKey) => setSort({ ...s(), key, dir: s().key === key ? s().dir : DEFAULT_DIR[key] });
  return (
    <div class="pop" ref={(el) => (root = el)}>
      <button
        class="ibtn lbl"
        aria-haspopup="menu"
        aria-expanded={ab(open())}
        aria-label={`Sort: ${KEY_LABEL[s().key]}, ${DIR_LABEL[s().key][s().dir]}`}
        title="Sort"
        onClick={() => setOpen(!open())}
      >
        <Icon name="sort" />
        <span class="hide-sm">{KEY_LABEL[s().key]}</span>
      </button>
      <Show when={open()}>
        <div class="menu" role="menu" aria-label="Sort">
          <div class="mhead">Sort by</div>
          <For each={['name', 'size', 'mtime', 'kind'] as SortKey[]}>
            {(k) => (
              <button class="mi" role="menuitemradio" aria-checked={ab(s().key === k)} onClick={() => pick(k)}>
                {KEY_LABEL[k]}
                <Show when={s().key === k}>
                  <Icon name="check" class="ck" />
                </Show>
              </button>
            )}
          </For>
          <div class="msep" />
          <For each={['asc', 'desc'] as SortDir[]}>
            {(d) => (
              <button
                class="mi"
                role="menuitemradio"
                aria-checked={ab(s().dir === d)}
                onClick={() => setSort({ ...s(), dir: d })}
              >
                {DIR_LABEL[s().key][d]}
                <Show when={s().dir === d}>
                  <Icon name="check" class="ck" />
                </Show>
              </button>
            )}
          </For>
          <div class="msep" />
          <button
            class="mi"
            role="menuitemcheckbox"
            aria-checked={ab(s().foldersFirst)}
            onClick={() => setSort({ ...s(), foldersFirst: !s().foldersFirst })}
          >
            Folders first
            <Show when={s().foldersFirst}>
              <Icon name="check" class="ck" />
            </Show>
          </button>
        </div>
      </Show>
    </div>
  );
}

/** View switch, sort menu and hidden-files toggle. Lives in the header's action bar. */
export function Controls() {
  return (
    <div class="bctl">
      <div class="seg" role="group" aria-label="View">
        <button aria-pressed={ab(view() === 'list')} aria-label="List view" title="List view" onClick={() => setView('list')}>
          <Icon name="list" />
        </button>
        <button aria-pressed={ab(view() === 'grid')} aria-label="Grid view" title="Grid view" onClick={() => setView('grid')}>
          <Icon name="grid" />
        </button>
      </div>
      <SortMenu />
      <button
        class="ibtn"
        aria-pressed={ab(showHidden())}
        aria-label={showHidden() ? 'Hide hidden files' : 'Show hidden files'}
        title={showHidden() ? 'Hide hidden files' : 'Show hidden files'}
        onClick={() => setShowHidden(!showHidden())}
      >
        <Icon name={showHidden() ? 'eye' : 'eyeoff'} />
      </button>
    </div>
  );
}

/** Type filter chips and the item summary, below the header's top bar. */
export function SubBar(props: { entries: Entry[]; shown: Entry[]; filter: FilterId }) {
  const chips = () => filterChips(props.entries);
  const bytes = () => props.shown.reduce((n, e) => n + (e.isDir ? 0 : e.size), 0);
  return (
    <div class="hdr-sub">
      <div class="chips" role="group" aria-label="Filter by type">
        <For each={chips()} keyed={(c) => c.id}>
          {(c) => (
            <button class="chip" aria-pressed={ab(props.filter === c().id)} onClick={() => setFilter(c().id)}>
              {c().label}
              <small>{c().count.toLocaleString()}</small>
            </button>
          )}
        </For>
      </div>
      <div class="summary">
        <b>
          {props.shown.length.toLocaleString()} {props.shown.length === 1 ? 'item' : 'items'}
        </b>
        &nbsp;· {formatSize(bytes())}
      </div>
    </div>
  );
}
