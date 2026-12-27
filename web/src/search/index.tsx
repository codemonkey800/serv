import { For, Match, Show, Switch } from '@solidjs/web';
import { createEffect, createSignal, flush, onSettled } from 'solid-js';
import { search } from '../api/client';
import { isAbort } from '../api/error';
import type { Entry, SearchResult } from '../api/types';
import { browseUrl, dir, mode, navigate, viewUrl } from '../app/router';
import { registerEntryActions, type EntryAction, type EntryContext } from '../browser/entry';
import { browserHandle, type BrowserHandle } from '../browser/hooks';
import { menuRequest, openMenu } from '../browser/menu';
import { setFilter } from '../browser/order';
import { createLongPress } from '../browser/shared';
import { formatRelativeTime, formatSize } from '../lib/format';
import { Icon, KindIcon } from '../lib/icons';
import { isMac, useShortcut } from '../lib/keys';
import type { MenuAnchor, MenuItem } from '../lib/menu';
import './search.css';

export const DEBOUNCE_MS = 80;
export const RETRY_MS = 500;
export const LIMIT = 200;
/** The browser's hidden-files toggle, persisted by the browser. `1` or `true` means on. */
export const HIDDEN_KEY = 'serv:hidden';

export type SearchScope = 'folder' | 'all';

export interface Segment {
  text: string;
  hit: boolean;
}

/** Splits `name` into runs, marking chars whose position in `path` is in `indices`. */
export function highlight(path: string, name: string, indices: number[]): Segment[] {
  // Indices count chars (code points) in the full path; the name is its last segment.
  const full = Array.from(path.endsWith('/') ? path.slice(0, -1) : path);
  const chars = Array.from(name);
  const offset = full.length - chars.length;
  const hits = new Set(indices);
  const out: Segment[] = [];
  chars.forEach((c, i) => {
    const hit = hits.has(offset + i);
    const last = out[out.length - 1];
    if (last && last.hit === hit) last.text += c;
    else out.push({ text: c, hit });
  });
  return out;
}

/** The folder holding a result, without leading or trailing slashes, or `/` for the root. */
export function parentOf(path: string): string {
  const p = path.endsWith('/') ? path.slice(0, -1) : path;
  const i = p.lastIndexOf('/');
  return i <= 0 ? '/' : p.slice(0, i + 1);
}

function displayFolder(path: string): string {
  const d = parentOf(path);
  return d === '/' ? '/' : d.replace(/^\/|\/$/g, '');
}

/** Browser URL for a result's folder, with the result selected through the hash. */
export function revealUrl(r: Pick<SearchResult, 'path' | 'name'>): string {
  return browseUrl(parentOf(r.path)) + '#' + encodeURIComponent(r.name);
}

/** The size and modified time shown on a filtered result. A folder has no size. */
function details(r: SearchResult): string {
  const parts: string[] = [];
  if (!r.isDir) parts.push(formatSize(r.size));
  if (r.mtime > 0) parts.push(formatRelativeTime(r.mtime));
  return parts.join(' · ');
}

function hiddenOn(): boolean {
  try {
    const v = localStorage.getItem(HIDDEN_KEY);
    return v === '1' || v === 'true';
  } catch {
    return false;
  }
}

// ---- state ----

const [isOpen, setOpen] = createSignal(false);
const [query, setQuery] = createSignal('');
const [scope, setScopeSignal] = createSignal<SearchScope>('folder');
const [results, setResults] = createSignal<SearchResult[]>([]);
const [indexing, setIndexing] = createSignal(false);
/** What the server took as filters in the last answer. The query is never parsed here. */
const [filters, setFilters] = createSignal<string[]>([]);
const [pending, setPending] = createSignal(false);
const [error, setError] = createSignal<string | null>(null);
const [active, setActive] = createSignal(0);

// Plain mirrors: a signal read right after a write returns the old value until flush.
let cur = { q: '', scope: 'folder' as SearchScope, active: 0, results: [] as SearchResult[] };
let debounce: ReturnType<typeof setTimeout> | undefined;
let retry: ReturnType<typeof setTimeout> | undefined;
let controller: AbortController | undefined;
let returnFocus: HTMLElement | null = null;
/** True while a finger is down on a result. */
let touching = false;

function cancel() {
  clearTimeout(debounce);
  clearTimeout(retry);
  controller?.abort();
  controller = undefined;
  touching = false;
}

function setActiveIndex(i: number) {
  cur.active = i;
  setActive(i);
}

function show(list: SearchResult[]) {
  cur.results = list;
  setResults(list);
  setActiveIndex(0);
}

async function run() {
  clearTimeout(retry);
  controller?.abort();
  const q = cur.q.trim();
  if (!q) {
    controller = undefined;
    setPending(false);
    setIndexing(false);
    setFilters([]);
    show([]);
    return;
  }
  const ctl = new AbortController();
  controller = ctl;
  setPending(true);
  try {
    const res = await search(
      q,
      { limit: LIMIT, hidden: hiddenOn(), path: cur.scope === 'folder' ? dir() : undefined },
      ctl.signal,
    );
    if (controller !== ctl) return;
    // A refresh swaps the rows: under a finger that ends its long press, and under an open menu it
    // moves the highlight off the menu's result and, by scrolling the list back up, closes it.
    // Leave the list be and ask again.
    if (touching || menuRequest()) {
      retry = setTimeout(() => void run(), RETRY_MS);
      return;
    }
    setError(null);
    setIndexing(res.indexing);
    setFilters(res.filters);
    show(res.results);
    if (res.indexing) {
      retry = setTimeout(() => void run(), RETRY_MS);
    } else {
      setPending(false);
    }
  } catch (e) {
    if (isAbort(e) || controller !== ctl) return;
    setPending(false);
    setIndexing(false);
    setError(e instanceof Error ? e.message : 'Search failed');
    setFilters([]);
    show([]);
  }
}

function onQuery(q: string) {
  cur.q = q;
  setQuery(q);
  // Abort the request in flight right away; the next one waits for the debounce.
  cancel();
  setPending(!!q.trim());
  debounce = setTimeout(() => void run(), DEBOUNCE_MS);
}

export function setSearchScope(s: SearchScope) {
  if (cur.scope === s) return;
  cur.scope = s;
  setScopeSignal(s);
  cancel();
  void run();
}

/** Opens the palette. A header trigger button can call this. */
export function openSearch() {
  if (isOpen()) return;
  const el = document.activeElement;
  returnFocus = el instanceof HTMLElement && el !== document.body ? el : null;
  setOpen(true);
  // Reopening keeps the last query, so refresh its results.
  if (cur.q.trim()) void run();
}

export function closeSearch() {
  cancel();
  setPending(false);
  setOpen(false);
  const el = returnFocus;
  returnFocus = null;
  if (el?.isConnected) el.focus();
}

/** Resets module state. For tests. */
export function resetSearch() {
  cancel();
  cur = { q: '', scope: 'folder', active: 0, results: [] };
  returnFocus = null;
  setOpen(false);
  setQuery('');
  setScopeSignal('folder');
  setResults([]);
  setIndexing(false);
  setFilters([]);
  setPending(false);
  setError(null);
  setActive(0);
}

function move(delta: number) {
  const n = cur.results.length;
  if (!n) return;
  setActiveIndex((cur.active + delta + n) % n);
}

function openResult(r: SearchResult | undefined, reveal: boolean) {
  if (!r) return;
  closeSearch();
  if (reveal) navigate(revealUrl(r));
  else navigate(r.isDir ? browseUrl(r.path) : viewUrl(r.path));
}

// ---- the menu on a result ----

/**
 * The listing's own entry for a result in the browsed folder, which knows what a result doesn't
 * (a symlink, say), else one built from the result.
 */
function menuTarget(r: SearchResult, h: BrowserHandle) {
  const browsed = parentOf(r.path) === h.dir();
  const listed = browsed ? h.entries().find((e) => e.path === r.path) : undefined;
  const entry: Entry = listed ?? {
    name: r.name,
    path: r.path,
    kind: r.kind,
    isDir: r.isDir,
    size: r.size,
    mtime: r.mtime,
    mime: '',
    isSymlink: false,
    hidden: r.name.startsWith('.'),
  };
  return { kind: 'entry' as const, entry, where: 'search' as const, unlisted: browsed && !listed };
}

/**
 * Puts an entry of the browsed folder on screen for an action that changes it. The write layer acts
 * only on the listing, so an open file is closed, and an inline rename needs the entry's row.
 */
function showInListing(h: BrowserHandle, path: string) {
  if (mode() !== 'browse') {
    navigate(browseUrl(h.dir()));
    flush();
    // Unsaved edits held the viewer open.
    if (mode() !== 'browse') return;
  }
  const has = (list: Entry[]) => list.some((e) => e.path === path);
  if (has(h.entries()) && !has(h.shown())) {
    setFilter('all');
    flush();
  }
  h.reveal(path);
}

/** A picked action leaves the palette first. */
function leaveFor(item: MenuItem, h: BrowserHandle, path: string) {
  closeSearch();
  if (item.group === 'change' || item.group === 'delete') showInListing(h, path);
  // The palette is gone before the action looks for what has focus.
  flush();
}

/** True when there was a menu to open. */
function openResultMenu(r: SearchResult | undefined, anchor: MenuAnchor): boolean {
  const h = browserHandle();
  if (!r || !h) return false;
  const target = menuTarget(r, h);
  openMenu({ target, anchor, onPick: (item) => leaveFor(item, h, target.entry.path) });
  return true;
}

/** The key that shows the active result in its folder, as this platform spells it. */
const revealKeys = () => (isMac() ? '⌘↵' : 'Ctrl+↵');

function searchActions(ctx: EntryContext): EntryAction[] {
  if (ctx.where !== 'search') return [];
  return [
    {
      id: 'reveal',
      label: 'Show in folder',
      icon: 'reveal',
      group: 'open',
      // The palette binds the key itself, on the active result.
      kbd: revealKeys(),
      run: (c) => navigate(revealUrl(c.entry)),
    },
  ];
}

// ---- view ----

function ResultRow(props: { r: SearchResult; index: () => number; onMenu: (x: number, y: number) => void }) {
  const on = () => active() === props.index();
  const filtered = () => filters().length > 0;
  let lastPointer = 'mouse';
  const press = createLongPress((x, y) => props.onMenu(x, y));
  return (
    <div
      class={'pr' + (on() ? ' on' : '') + (filtered() ? ' meta' : '')}
      role="option"
      id={`pal-opt-${props.index()}`}
      aria-selected={on() ? 'true' : 'false'}
      onMouseMove={() => {
        // The highlight stays on the result an open menu is for.
        if (!menuRequest() && cur.active !== props.index()) setActiveIndex(props.index());
      }}
      onPointerDown={(e: PointerEvent) => {
        press.reset();
        lastPointer = e.pointerType || 'mouse';
        if (lastPointer !== 'touch') return;
        touching = true;
        press.wait(e);
      }}
      onContextMenu={(e: MouseEvent) => {
        // Android sends this for a long press, before or after the timer. iOS doesn't.
        if (((e as Partial<PointerEvent>).pointerType || lastPointer) === 'touch') {
          e.preventDefault();
          press.take(e.clientX, e.clientY);
          return;
        }
        // `Shift` asks for the browser's own menu.
        if (e.shiftKey) return;
        e.preventDefault();
        props.onMenu(e.clientX, e.clientY);
      }}
      onClick={(e: MouseEvent) => openResult(props.r, e.metaKey || e.ctrlKey)}
    >
      <KindIcon kind={props.r.kind} />
      <div class="pn">
        <b>
          <For each={highlight(props.r.path, props.r.name, props.r.indices)}>
            {(s) => (s.hit ? <mark>{s.text}</mark> : s.text)}
          </For>
        </b>
        <small>{displayFolder(props.r.path)}</small>
      </div>
      <Show when={filtered()}>
        <span class="pm">{details(props.r)}</span>
      </Show>
      <span class="pk">{on() ? '↵ Open' : ''}</span>
    </div>
  );
}

function Palette() {
  let input: HTMLInputElement | undefined;
  let list: HTMLDivElement | undefined;

  const opt = { scope: 'dialog' as const, inInput: true };
  useShortcut('Escape', () => closeSearch(), opt);
  useShortcut('ArrowDown', () => move(1), opt);
  useShortcut('ArrowUp', () => move(-1), opt);
  useShortcut('ctrl+n', () => move(1), opt);
  useShortcut('ctrl+p', () => move(-1), opt);
  useShortcut('Enter', () => openResult(cur.results[cur.active], false), opt);
  useShortcut('mod+Enter', () => openResult(cur.results[cur.active], true), opt);
  const menuFromKeys = () => {
    const el = list?.querySelector<HTMLElement>(`#pal-opt-${cur.active}`);
    if (!el) return;
    el.scrollIntoView?.({ block: 'nearest' });
    input?.focus();
    openResultMenu(cur.results[cur.active], { el });
  };
  useShortcut('shift+F10', menuFromKeys, opt);
  useShortcut('ContextMenu', menuFromKeys, opt);

  const menuFromPointer = (x: number, y: number, r: SearchResult, index: number) => {
    // A press may have moved focus off the field, which is where closing the menu has to return it.
    input?.focus();
    if (openResultMenu(r, { x, y })) setActiveIndex(index);
  };

  // A press outside the menu closes it on the way down, so by the time the scrim hears of the press
  // there is no telling there was one, unless it is noted first.
  let pressedOverMenu = false;
  const notePress = () => (pressedOverMenu = !!menuRequest());
  // A menu closed without giving focus back (the window lost focus, say) leaves it on the body.
  createEffect(
    () => !!menuRequest(),
    (open, was) => {
      if (was && !open && document.activeElement === document.body) input?.focus();
    },
  );

  // A scroll takes the finger over with a cancel.
  const lift = () => (touching = false);

  onSettled(() => {
    input?.focus();
    input?.select();
    // On the window, so it runs before the menu's own listener on the document.
    window.addEventListener('pointerdown', notePress, true);
    window.addEventListener('pointerup', lift, true);
    window.addEventListener('pointercancel', lift, true);
    return () => {
      window.removeEventListener('pointerdown', notePress, true);
      window.removeEventListener('pointerup', lift, true);
      window.removeEventListener('pointercancel', lift, true);
    };
  });

  createEffect(
    () => active(),
    (i) => {
      const el = list?.querySelector<HTMLElement>(`#pal-opt-${i}`);
      el?.scrollIntoView?.({ block: 'nearest' });
    },
  );

  const empty = () => !!query().trim() && !pending() && !results().length && !error();

  return (
    <div
      class="scrim pal-wrap"
      role="presentation"
      onMouseDown={(e: MouseEvent) => {
        if (e.target !== e.currentTarget) return;
        // This press only closed the menu. Focus stays in the palette.
        if (pressedOverMenu) e.preventDefault();
        else closeSearch();
      }}
    >
      <div class="pal" role="dialog" aria-modal="true" aria-label="Search">
        <div class="pal-in">
          <Icon name="search" />
          <input
            ref={(el: HTMLInputElement) => (input = el)}
            value={query()}
            placeholder={scope() === 'folder' ? 'Search names in this folder and below' : 'Search all names'}
            autocomplete="off"
            spellcheck={false}
            aria-label="Search"
            role="combobox"
            aria-expanded={results().length > 0 ? 'true' : 'false'}
            aria-controls="pal-res"
            aria-activedescendant={results().length ? `pal-opt-${active()}` : undefined}
            onInput={(e: InputEvent) => onQuery((e.currentTarget as HTMLInputElement).value)}
          />
          <div class="seg pal-scope" role="radiogroup" aria-label="Search scope">
            <button
              type="button"
              role="radio"
              aria-checked={scope() === 'folder' ? 'true' : 'false'}
              onClick={() => setSearchScope('folder')}
            >
              This folder
            </button>
            <button type="button" role="radio" aria-checked={scope() === 'all' ? 'true' : 'false'} onClick={() => setSearchScope('all')}>
              Everywhere
            </button>
          </div>
          <kbd class="hide-sm">Esc</kbd>
        </div>
        <div class="pal-res" id="pal-res" role="listbox" aria-label="Results" ref={(el: HTMLDivElement) => (list = el)}>
          <For each={results()}>
            {(r, i) => <ResultRow r={r} index={i} onMenu={(x, y) => menuFromPointer(x, y, r, i())} />}
          </For>
          <Show when={error()}>
            <div class="pal-none" role="alert">
              <b>Search failed</b>
              <br />
              {error()}
            </div>
          </Show>
          <Show when={empty() && indexing()}>
            <div class="pal-none">
              <b>No match for “{query().trim()}” yet</b>
              <br />
              Indexing is still running, so results can be incomplete. Keep typing or wait a moment.
            </div>
          </Show>
          <Show when={empty() && !indexing()}>
            <div class="pal-none">
              <b>No matches</b>
            </div>
          </Show>
        </div>
        <div class="pal-foot">
          {/* Each of these takes the free width, so the key hints stay on the right. */}
          <Switch fallback={<span class="pal-sp" />}>
            <Match when={indexing()}>
              <div class="idx">
                <span>
                  <i class="spin" />
                  <b>Indexing…</b>
                </span>
                <div class="bar ind" role="progressbar" aria-label="Indexing">
                  <i />
                </div>
              </div>
            </Match>
            <Match when={filters().length > 0}>
              <div class="pal-filters" role="group" aria-label="Active filters">
                <For each={filters()}>{(f) => <span class="chip">{f}</span>}</For>
              </div>
            </Match>
            <Match when={!query().trim()}>
              <span class="pal-tip hide-sm">
                Filter with <code>size:&gt;100mb</code> or <code>newer:7d</code>
              </span>
            </Match>
          </Switch>
          <div class="keys hide-sm">
            <span>
              <kbd>↑</kbd> <kbd>↓</kbd> move
            </span>
            <span>
              <kbd>↵</kbd> open
            </span>
            <span>
              <kbd>{revealKeys()}</kbd> show in folder
            </span>
          </div>
        </div>
      </div>
    </div>
  );
}

export function SearchPalette() {
  useShortcut('/', () => openSearch());
  useShortcut('mod+k', () => openSearch(), { inInput: true });
  // After the browser's and the write layer's, so it closes the menu's first group.
  onSettled(() => registerEntryActions(searchActions, 2));
  return (
    <Show when={isOpen()}>
      <Palette />
    </Show>
  );
}
