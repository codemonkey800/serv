import { createSignal } from 'solid-js';
import type { Entry, EntryKind } from '../api/types';
import { naturalCompare } from '../lib/format';

export type SortKey = 'name' | 'size' | 'mtime' | 'kind';
export type SortDir = 'asc' | 'desc';

export interface Sort {
  key: SortKey;
  dir: SortDir;
  foldersFirst: boolean;
}

/** Filter chip groups. `all` shows everything. */
export type FilterId =
  | 'all'
  | 'folders'
  | 'images'
  | 'video'
  | 'audio'
  | 'documents'
  | 'code'
  | 'fonts'
  | 'archives'
  | 'other';

export interface Order {
  sort: Sort;
  filter: FilterId;
}

export const SORT_KEYS: readonly SortKey[] = ['name', 'size', 'mtime', 'kind'];

/** Direction a key gets when it is first picked: names A to Z, sizes and dates largest first. */
export const DEFAULT_DIR: Record<SortKey, SortDir> = {
  name: 'asc',
  size: 'desc',
  mtime: 'desc',
  kind: 'asc',
};

export const DEFAULT_SORT: Sort = { key: 'name', dir: 'asc', foldersFirst: true };

const GROUP: Record<EntryKind, FilterId> = {
  directory: 'folders',
  image: 'images',
  video: 'video',
  audio: 'audio',
  pdf: 'documents',
  markdown: 'documents',
  text: 'documents',
  html: 'documents',
  code: 'code',
  csv: 'code',
  json: 'code',
  font: 'fonts',
  archive: 'archives',
  other: 'other',
};

export const FILTER_LABEL: Record<FilterId, string> = {
  all: 'All',
  folders: 'Folders',
  images: 'Images',
  video: 'Video',
  audio: 'Audio',
  documents: 'Documents',
  code: 'Code & data',
  fonts: 'Fonts',
  archives: 'Archives',
  other: 'Other',
};

const FILTER_ORDER: readonly FilterId[] = [
  'folders',
  'images',
  'video',
  'audio',
  'documents',
  'code',
  'fonts',
  'archives',
  'other',
];

export const groupOf = (e: Entry): FilterId => (e.isDir ? 'folders' : GROUP[e.kind] ?? 'other');

export interface Chip {
  id: FilterId;
  label: string;
  count: number;
}

/** `All`, then one chip per group present in `entries`, in a fixed order. */
export function filterChips(entries: readonly Entry[]): Chip[] {
  const counts = new Map<FilterId, number>();
  for (const e of entries) {
    const g = groupOf(e);
    counts.set(g, (counts.get(g) ?? 0) + 1);
  }
  const chips: Chip[] = [{ id: 'all', label: FILTER_LABEL.all, count: entries.length }];
  for (const id of FILTER_ORDER) {
    const n = counts.get(id);
    if (n) chips.push({ id, label: FILTER_LABEL[id], count: n });
  }
  return chips;
}

function compareBy(key: SortKey, a: Entry, b: Entry): number {
  switch (key) {
    case 'size':
      return a.size - b.size;
    case 'mtime':
      return a.mtime - b.mtime;
    case 'kind':
      return naturalCompare(kindLabel(a), kindLabel(b));
    default:
      return 0;
  }
}

/** Sorts a copy. Ties fall back to natural name order, so every mode is stable and predictable. */
export function sortEntries(entries: readonly Entry[], sort: Sort): Entry[] {
  const sign = sort.dir === 'desc' ? -1 : 1;
  return entries.slice().sort((a, b) => {
    if (sort.foldersFirst && a.isDir !== b.isDir) return a.isDir ? -1 : 1;
    const c = compareBy(sort.key, a, b);
    if (c !== 0) return c * sign;
    const n = naturalCompare(a.name, b.name);
    return sort.key === 'name' ? n * sign : n;
  });
}

export function filterEntries(entries: readonly Entry[], filter: FilterId): Entry[] {
  if (filter === 'all') return entries.slice();
  return entries.filter((e) => groupOf(e) === filter);
}

/** Filters, then sorts. ViewerFrame uses this to order siblings like the browser does. */
export function orderEntries(entries: readonly Entry[], order: Order = browserOrder()): Entry[] {
  return sortEntries(filterEntries(entries, order.filter), order.sort);
}

// ---- kind column text ----

const KIND_NOUN: Partial<Record<EntryKind, string>> = {
  image: 'image',
  video: 'video',
  audio: 'audio',
  font: 'font',
  archive: 'archive',
  code: 'source',
};
const KIND_FIXED: Partial<Record<EntryKind, string>> = {
  directory: 'Folder',
  pdf: 'PDF document',
  markdown: 'Markdown',
  text: 'Plain text',
  csv: 'CSV',
  json: 'JSON',
  html: 'HTML',
};

function ext(name: string): string {
  const i = name.lastIndexOf('.');
  return i > 0 ? name.slice(i + 1).toUpperCase() : '';
}

/**
 * `JPEG image`, `MP3 audio`, `PDF document`, `Folder`. `kind::label` in `src/kind.rs` mirrors this
 * for the plain `?raw` / `?simple` listings, so keep the two in step.
 */
export function kindLabel(e: Entry): string {
  if (e.isDir) return 'Folder';
  const fixed = KIND_FIXED[e.kind];
  if (fixed) return fixed;
  const x = ext(e.name);
  const noun = KIND_NOUN[e.kind];
  if (noun) return x ? `${x === 'JPG' ? 'JPEG' : x} ${noun}` : noun[0].toUpperCase() + noun.slice(1);
  return x ? `${x} file` : 'File';
}

// ---- persisted state ----

function load(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
function save(key: string, v: string) {
  try {
    localStorage.setItem(key, v);
  } catch {
    // storage full or blocked: the setting lasts for this page only
  }
}

const META_SORT = 'serv-sort';
const SERVER_KEY: Record<string, SortKey> = { name: 'name', size: 'size', date: 'mtime', kind: 'kind' };

/**
 * The order the server starts folders in (`--sort`, `--order`), read from the shell's
 * `<meta name="serv-sort" content="date desc">` tag. Anything missing or malformed gives the
 * built-in name order. `date` is the flag's word for the `mtime` key.
 */
export function defaultSort(): Sort {
  if (typeof document === 'undefined') return { ...DEFAULT_SORT };
  const content = document.querySelector(`meta[name="${META_SORT}"]`)?.getAttribute('content') ?? '';
  const [word, order, ...rest] = content.split(' ');
  const key = Object.hasOwn(SERVER_KEY, word) ? SERVER_KEY[word] : undefined;
  if (!key || rest.length || (order !== 'asc' && order !== 'desc')) return { ...DEFAULT_SORT };
  return { key, dir: order, foldersFirst: true };
}

/** Reads a saved sort. A missing or malformed one gives `fallback`, the server's default. */
export function parseSort(raw: string | null, fallback: Sort = defaultSort()): Sort {
  try {
    const v = JSON.parse(raw ?? '') as Partial<Sort>;
    if (!v || !SORT_KEYS.includes(v.key as SortKey)) return { ...fallback };
    return {
      key: v.key as SortKey,
      dir: v.dir === 'desc' ? 'desc' : 'asc',
      foldersFirst: v.foldersFirst !== false,
    };
  } catch {
    return { ...fallback };
  }
}

/** Tests only: sets the `serv-sort` meta tag (`null` removes it). Call `resetOrder` after. */
export function setDefaultSortForTest(content: string | null): void {
  document.querySelector(`meta[name="${META_SORT}"]`)?.remove();
  if (content !== null) {
    const m = document.createElement('meta');
    m.name = META_SORT;
    m.content = content;
    document.head.appendChild(m);
  }
}

export type View = 'list' | 'grid';

// Module signals: written from handlers, so ownedWrite keeps a write during a render legal too.
const [order, setOrderSignal] = createSignal<Order>(
  { sort: parseSort(load('serv:sort')), filter: 'all' },
  { ownedWrite: true },
);
const [view, setViewSignal] = createSignal<View>(load('serv:view') === 'grid' ? 'grid' : 'list', {
  ownedWrite: true,
});
const [showHidden, setHiddenSignal] = createSignal(load('serv:hidden') === '1', { ownedWrite: true });

/** The browser's current sort and filter. Reactive. */
export const browserOrder = order;
export { view, showHidden };

export function setSort(sort: Sort) {
  setOrderSignal((o) => ({ ...o, sort }));
  save('serv:sort', JSON.stringify(sort));
}

/** Picks a key. Picking the current key again flips the direction. */
export function sortBy(key: SortKey) {
  const s = order().sort;
  setSort(s.key === key ? { ...s, dir: s.dir === 'asc' ? 'desc' : 'asc' } : { ...s, key, dir: DEFAULT_DIR[key] });
}

export function setFilter(filter: FilterId) {
  setOrderSignal((o) => (o.filter === filter ? o : { ...o, filter }));
}

export function setView(v: View) {
  setViewSignal(v);
  save('serv:view', v);
}

export function setShowHidden(on: boolean) {
  setHiddenSignal(on);
  save('serv:hidden', on ? '1' : '0');
}

/** Test hook: re-reads the persisted settings. */
export function resetOrder() {
  setOrderSignal({ sort: parseSort(load('serv:sort')), filter: 'all' });
  setViewSignal(load('serv:view') === 'grid' ? 'grid' : 'list');
  setHiddenSignal(load('serv:hidden') === '1');
}
