import { Match, Portal, Show, Switch } from '@solidjs/web';
import { createEffect, createMemo, createSignal, onCleanup, onSettled, runWithOwner } from 'solid-js';
import { list, listings } from '../api/cache';
import { ApiError, isAbort, isApiError } from '../api/error';
import { currentInfo, info } from '../api/info';
import type { Entry, Listing, Op } from '../api/types';
import { browseUrl, dir, hash, mode, navigate, path, viewUrl } from '../app/router';
import { formatSize } from '../lib/format';
import { isEditable, useShortcut } from '../lib/keys';
import type { MenuAnchor } from '../lib/menu';
import { browserActions } from './actions';
import { batchActions, registerBatchActions } from './batch';
import { Controls, SubBar } from './Controls';
import { actionKeys, entryActions, entryContext, folderActions } from './entry';
import { registerBrowserActions } from './entry-actions';
import { EntryDialogs } from './EntryDialogs';
import { MenuHost } from './EntryMenu';
import { Grid } from './Grid';
import { List } from './List';
import { openMenu } from './menu';
import { browserOrder, filterEntries, groupOf, setFilter, setShowHidden, showHidden, sortEntries, view } from './order';
import { registerBrowser } from './hooks';
import { findReadme } from './readme';
import ReadmePanel from './ReadmePanel';
import {
  childToward,
  clearPicked,
  cursor,
  cursorOff,
  picked,
  pickOnly,
  prune,
  recall,
  remember,
  select,
  selectAll,
  selectRange,
  setPicked,
  toggle,
} from './selection';
import { SelectionBar } from './SelectionBar';
import type { ViewHandle } from './shared';
import { Empty, Failed, Forbidden, Loading, NotFound, Unauthorized } from './States';
import './browser.css';

export { browserOrder, orderEntries } from './order';
export { browserHandle, rowSlot, setRowSlot, type BrowserHandle, type RowSlot } from './hooks';

type Load =
  | { status: 'loading'; dir: string }
  | { status: 'ok'; dir: string; listing: Listing }
  | { status: 'error'; dir: string; error: ApiError };

const parentOf = (d: string): string | null => {
  if (d === '/') return null;
  const t = d.slice(0, -1);
  return t.slice(0, t.lastIndexOf('/') + 1) || '/';
};

const NO_OPS: readonly Op[] = [];

const entriesOf = (l: Listing): Entry[] => (Array.isArray(l?.entries) ? l.entries : []);

/** The entry name a `#name` hash points at, or null when empty or malformed. */
export function hashName(h: string): string | null {
  const raw = h.startsWith('#') ? h.slice(1) : h;
  if (!raw) return null;
  try {
    return decodeURIComponent(raw);
  } catch {
    return null;
  }
}

/** The folder browser: list or grid of the router's folder, with sort, filter and keyboard. */
export function Browser() {
  const [load, setLoad] = createSignal<Load>({ status: 'loading', dir: dir() }, { ownedWrite: true });
  const [retry, setRetry] = createSignal(0, { ownedWrite: true });
  const [hdr, setHdr] = createSignal<HTMLElement | null>(null, { ownedWrite: true });
  let root: HTMLElement | undefined;
  let handle: ViewHandle | undefined;

  info().catch(() => {});

  // ---- data ----
  const key = createMemo(() => `${dir()}\n${showHidden() ? 1 : 0}\n${retry()}`);
  createEffect(key, (k) => {
    const [d, h] = k.split('\n');
    const hidden = h === '1';
    const hit = listings.get(d, hidden);
    if (hit) {
      setLoad({ status: 'ok', dir: d, listing: hit });
      return;
    }
    setLoad({ status: 'loading', dir: d });
    const ctrl = new AbortController();
    list(d, { hidden }, ctrl.signal).then(
      (l) => {
        if (!ctrl.signal.aborted) setLoad({ status: 'ok', dir: d, listing: l });
      },
      (e) => {
        if (isAbort(e) || ctrl.signal.aborted) return;
        const error = isApiError(e) ? e : new ApiError('unknown', String(e), 0);
        setLoad({ status: 'error', dir: d, error });
      },
    );
    return () => ctrl.abort();
  });

  const entries = createMemo(() => {
    const l = load();
    return l.status === 'ok' ? entriesOf(l.listing) : [];
  });
  const can = createMemo((prev?: readonly Op[]): readonly Op[] => {
    const l = load();
    // The last folder's operations stand while the next one loads, except at the top level of several
    // served folders, which takes no writes.
    if (l.status === 'loading') return l.dir === '/' && currentInfo()?.multiRoot ? NO_OPS : (prev ?? NO_OPS);
    return l.status === 'ok' && Array.isArray(l.listing?.can) ? l.listing.can : NO_OPS;
  });
  const shown = createMemo(() => sortEntries(filterEntries(entries(), browserOrder().filter), browserOrder().sort));
  // The README comes from the listing's own entries, so every listing rule applies to it.
  const readme = createMemo(() => findReadme(entries()));
  const dirPaths = createMemo(() => new Set(entries().filter((e) => e.isDir).map((e) => e.path.replace(/\/+$/, ''))));
  const indexOf = createMemo(() => new Map(shown().map((e, i) => [e.path, i] as const)));
  const cursorIndex = createMemo(() => {
    const c = cursor();
    return c == null ? -1 : (indexOf().get(c) ?? -1);
  });
  const pickedPaths = createMemo(picked);
  /** The picked entries in display order, else the cursor entry unless it was toggled off. */
  const selection = createMemo((): Entry[] => {
    const set = pickedPaths();
    if (set.size) return shown().filter((e) => set.has(e.path));
    const e = cursorOff() ? undefined : shown()[cursorIndex()];
    return e ? [e] : [];
  });
  const selectedPaths = createMemo(() => new Set(selection().map((e) => e.path)));
  // The header checkbox reports the picked set, so a plain single selection leaves it unchecked.
  const allChecked = createMemo((): 'true' | 'false' | 'mixed' => {
    const set = pickedPaths();
    if (!set.size) return 'false';
    const list = shown();
    if (list.every((e) => set.has(e.path))) return 'true';
    return list.some((e) => set.has(e.path)) ? 'mixed' : 'false';
  });
  /** The selected entry, when exactly one is. */
  const only = () => (selection().length === 1 ? selection()[0] : undefined);
  // What a screen reader is told. A loading listing shows nothing, which is not a change to report.
  const announcement = createMemo((prev?: string): string => {
    if (load().status === 'loading') return prev ?? '';
    const n = selection().length;
    if (n >= 2) return `${n.toLocaleString()} selected`;
    return prev ? 'Selection cleared' : '';
  });

  // A filter whose kind is gone from this folder falls back to All.
  createEffect(
    () => {
      const f = browserOrder().filter;
      return load().status === 'ok' && f !== 'all' && !entries().some((e) => groupOf(e) === f);
    },
    (stale) => {
      if (stale) setFilter('all');
    },
  );

  // ---- selection memory ----
  // A new folder starts with nothing picked: `select` empties the picked set.
  createEffect(dir, (d, prev) => {
    if (prev !== undefined && prev !== d) {
      // Going up restores the folder we came from; a new folder starts unfiltered.
      const child = childToward(prev, d);
      if (child) remember(d, child);
      setFilter('all');
    }
    select(d, recall(d));
  });
  // While a file is open in the viewer, it is the selection, so closing the viewer lands on it.
  createEffect(
    () => (mode() === 'view' ? path() : null),
    (p) => {
      if (p) select(dir(), p);
    },
  );
  // `#name` selects that entry when the listing loads or the hash changes, over any remembered
  // selection. Entries the hidden toggle or the type filter leave out are not selected. The same
  // listing loading again (the hidden toggle) keeps what was picked or toggled off.
  let lastHash: string | undefined;
  createEffect(
    () => {
      const l = load();
      return mode() === 'browse' && l.status === 'ok' && l.dir === dir() ? `${l.dir}\n${hash()}` : null;
    },
    (k) => {
      if (k == null) return;
      const again = k === lastHash;
      lastHash = k;
      if (again && (picked().size || cursorOff())) return;
      const name = hashName(hash());
      if (name == null) return;
      const i = shown().findIndex((e) => e.name === name);
      if (i < 0) return;
      select(dir(), shown()[i].path);
      queueMicrotask(() => handle?.scrollTo(i));
    },
  );
  // A README link opened a file: that file becomes the selection, but the listing stays where it
  // is, so closing the viewer lands back on the README. Cleared once browsing resumes.
  let fromReadme = false;
  createEffect(
    () => (mode() === 'browse' ? dir() : null),
    (d) => {
      if (d != null) fromReadme = false;
    },
  );
  // A filter change, the hidden toggle and a refresh drop what is no longer shown from the picked set.
  createEffect(
    () => {
      const l = load();
      return l.status !== 'loading' && l.dir === dir() ? shown() : null;
    },
    (now) => {
      if (now) prune(now.map((e) => e.path));
    },
  );
  // Keep the cursor on screen when it moves, the order changes, or the view switches.
  createEffect(
    () => [cursorIndex(), view(), load().status] as const,
    ([i]) => {
      if (i < 0 || fromReadme) return;
      queueMicrotask(() => handle?.scrollTo(i));
    },
  );

  // ---- actions ----
  const selectAt = (i: number) => {
    const e = shown()[i];
    if (e) select(dir(), e.path);
  };
  const open = (i: number) => {
    const e = shown()[i];
    if (!e) return;
    select(dir(), e.path);
    navigate(e.isDir ? browseUrl(e.path) : viewUrl(e.path));
  };
  /** The index `delta` away from the cursor, or the first one when the cursor isn't shown. */
  const step = (delta: number) => {
    const cur = cursorIndex();
    return cur < 0 ? 0 : Math.min(shown().length - 1, Math.max(0, cur + delta));
  };
  const move = (delta: number) => selectAt(step(delta));
  const shownPaths = () => shown().map((e) => e.path);
  const extend = (delta: number) => {
    const e = shown()[step(delta)];
    if (e) selectRange(shownPaths(), e.path);
  };
  const toggleAt = (i: number) => {
    const e = shown()[i];
    if (e) toggle(e.path, shown()[cursorIndex()]?.path);
  };
  const selectTo = (i: number) => {
    const e = shown()[i];
    if (e) selectRange(shownPaths(), e.path);
  };
  const toggleAll = () => (allChecked() === 'true' ? clearPicked() : selectAll(shownPaths()));
  /** True when the entry is one of two or more selected, which a menu acts on together. */
  const inSeveral = (i: number) => {
    const e = shown()[i];
    return !!e && selection().length > 1 && selectedPaths().has(e.path);
  };
  const contextSelect = (i: number) => {
    if (!inSeveral(i)) selectAt(i);
  };
  const pressSelect = (i: number) => {
    const e = shown()[i];
    if (e && !inSeveral(i)) pickOnly(e.path);
  };
  const toggleCursor = () => {
    const e = shown()[cursorIndex()];
    if (e) toggle(e.path);
  };
  const rowStep = () => handle?.columns() ?? 1;
  const toParent = () => {
    // A loaded listing knows its own parent, and the server sends null below a root that ends there.
    const l = load();
    const p = l.status === 'ok' && l.dir === dir() ? l.listing.parent : parentOf(dir());
    if (p) navigate(browseUrl(p));
  };

  const opts = { scope: 'browser' as const };
  useShortcut('j', () => move(rowStep()), opts);
  useShortcut('ArrowDown', () => move(rowStep()), opts);
  useShortcut('k', () => move(-rowStep()), opts);
  useShortcut('ArrowUp', () => move(-rowStep()), opts);
  useShortcut('ArrowRight', () => view() === 'grid' && move(1), opts);
  useShortcut('ArrowLeft', () => view() === 'grid' && move(-1), opts);
  useShortcut('shift+ArrowDown', () => extend(rowStep()), opts);
  useShortcut('shift+ArrowUp', () => extend(-rowStep()), opts);
  useShortcut('shift+ArrowRight', () => view() === 'grid' && extend(1), opts);
  useShortcut('shift+ArrowLeft', () => view() === 'grid' && extend(-1), opts);
  useShortcut(' ', toggleCursor, opts);
  useShortcut('mod+a', () => selectAll(shownPaths()), opts);
  useShortcut('Escape', clearPicked, opts);
  useShortcut('Enter', () => open(cursorIndex()), opts);
  useShortcut('o', () => open(cursorIndex()), opts);
  useShortcut('Backspace', toParent, opts);
  useShortcut('h', toParent, opts);
  useShortcut('g', () => shown().length && selectAt(0), opts);
  useShortcut('shift+g', () => shown().length && selectAt(shown().length - 1), opts);

  // ---- menus ----
  const menuAt = (i: number, anchor: MenuAnchor) => {
    const e = shown()[i];
    if (e) openMenu({ target: { kind: 'entry', entry: e, where: 'browser' }, anchor });
  };
  /** True when the folder shown is the router's and has loaded. */
  const listed = () => mode() === 'browse' && load().status === 'ok' && load().dir === dir();
  const onContextMenu = (e: MouseEvent) => {
    const t = e.target as Element;
    // A row or tile took it, or `Shift` asks for the browser's own menu.
    if (e.defaultPrevented || e.shiftKey || !listed()) return;
    // What is portalled into the header bubbles here too, but isn't part of the listing.
    if (!root?.contains(t) || isEditable(t) || t.closest('[data-readme], a, button, [role=menu]')) return;
    e.preventDefault();
    openMenu({ target: { kind: 'folder' }, anchor: { x: e.clientX, y: e.clientY } });
  };
  /** Where a menu opened from the keyboard goes when there is no row to put it by. */
  const corner = (): MenuAnchor => {
    const r = (root?.querySelector('.scroll, .state') ?? root)!.getBoundingClientRect();
    return { x: r.left + 8, y: r.top + 8 };
  };
  let frame = 0;
  onCleanup(() => cancelAnimationFrame(frame));
  const openFromKeys = () => {
    if (!listed()) return;
    const first = selection()[0];
    if (!first) return openMenu({ target: { kind: 'folder' }, anchor: corner() });
    handle?.scrollTo(indexOf().get(first.path)!);
    cancelAnimationFrame(frame);
    // The row may not be rendered until the scroll has been taken in.
    frame = requestAnimationFrame(() => {
      if (!listed() || !indexOf().has(first.path)) return;
      const el = [...root!.querySelectorAll<HTMLElement>('[data-path]')].find((x) => x.dataset.path === first.path);
      openMenu({ target: { kind: 'entry', entry: first, where: 'browser' }, anchor: el ? { el } : corner() });
    });
  };
  useShortcut('shift+F10', openFromKeys, opts);
  useShortcut('ContextMenu', openFromKeys, opts);

  // ---- action keys ----
  // A folder action runs whatever is selected; else the key goes to the selection's own action.
  const runKey = (spec: string) => {
    const has = (a: { keys?: string[] }) => !!a.keys?.includes(spec);
    const folder = { dir: dir(), can: can(), shown: shown() };
    const onFolder = folderActions(folder).find(has);
    if (onFolder) return onFolder.run(folder);
    const sel = selection();
    if (sel.length > 1) {
      const ctx = { dir: dir(), entries: sel, can: can() };
      batchActions(ctx).find(has)?.run(ctx);
    } else if (sel.length === 1) {
      const ctx = entryContext({ dir: dir(), can: can() }, sel[0], 'browser');
      entryActions(ctx).find(has)?.run(ctx);
    }
  };
  createEffect(
    () => actionKeys().join('\n'),
    (keys) => {
      // Without an owner: the effect's own cleanup unbinds them.
      const offs = runWithOwner(null, () =>
        (keys ? keys.split('\n') : []).map((spec) => useShortcut(spec, () => runKey(spec), opts)),
      );
      return () => offs.forEach((off) => off());
    },
  );

  // ---- header slots ----
  onSettled(() => {
    setHdr((root?.closest('.app')?.querySelector('.hdr') as HTMLElement | null) ?? null);
  });

  onSettled(() => registerBatchActions(browserActions, 0));
  onSettled(registerBrowserActions);

  // ---- write hooks: refresh in place, and the handle the write layer reads ----
  let refreshCtrl: AbortController | undefined;
  const refresh = (): Promise<void> => {
    const d = dir();
    const hidden = showHidden();
    listings.invalidate(d);
    refreshCtrl?.abort();
    const ctrl = (refreshCtrl = new AbortController());
    return list(d, { hidden }, ctrl.signal).then(
      (l) => {
        if (!ctrl.signal.aborted && dir() === d) setLoad({ status: 'ok', dir: d, listing: l });
      },
      (e) => {
        if (isAbort(e) || ctrl.signal.aborted || dir() !== d) return;
        setLoad({ status: 'error', dir: d, error: isApiError(e) ? e : new ApiError('unknown', String(e), 0) });
      },
    );
  };
  onSettled(() => {
    if (!root) return;
    return registerBrowser({
      dir,
      entries,
      can,
      shown,
      selected: only,
      selection,
      select: (p) => select(dir(), p),
      reveal: (p) => {
        const i = indexOf().get(p);
        if (i === undefined) return;
        select(dir(), p);
        // The cursor may be on it already, scrolled away, which moves nothing by itself.
        queueMicrotask(() => handle?.scrollTo(i));
      },
      setSelection: setPicked,
      view,
      root,
      refresh,
    });
  });

  const viewProps = {
    entries: shown,
    cursorIndex,
    isSelected: (p: string) => selectedPaths().has(p),
    selecting: () => pickedPaths().size > 0,
    multiple: () => selection().length > 1,
    allChecked,
    toggleAll,
    select: selectAt,
    toggle: toggleAt,
    selectTo,
    contextSelect,
    pressSelect,
    menu: menuAt,
    open,
    bind: (h: ViewHandle) => (handle = h),
    after: () => (
      <Show when={currentInfo()?.readme === true && readme()}>
        {(r) => (
          <ReadmePanel
            readme={r()}
            active={mode() === 'browse'}
            dirs={dirPaths()}
            onOpenFile={() => (fromReadme = true)}
          />
        )}
      </Show>
    ),
  };

  const errorOf = () => {
    const l = load();
    return l.status === 'error' ? l.error : null;
  };
  // The selection bar takes the filter row's place, so nothing moves when it shows.
  const sub = () => (
    <Show
      when={selection().length >= 2}
      fallback={<SubBar entries={entries()} shown={shown()} filter={browserOrder().filter} />}
    >
      <SelectionBar dir={load().dir} entries={selection()} can={can()} />
    </Show>
  );

  return (
    <section class="browser" ref={(el) => (root = el)} aria-label="Folder" data-browser onContextMenu={onContextMenu}>
      <Show when={mode() === 'browse'}>
        <Show
          when={hdr()}
          fallback={
            <div class="bbar">
              {sub()}
              <Controls />
            </div>
          }
        >
          {(h) => (
            <>
              <Portal mount={h().querySelector('.hdr-top .actions') ?? h()}>
                <Controls />
              </Portal>
              <Portal mount={h()}>{sub()}</Portal>
            </>
          )}
        </Show>
      </Show>
      <Switch>
        <Match when={load().status === 'loading'}>
          <Loading />
        </Match>
        <Match when={errorOf()?.status === 404}>
          <NotFound dir={load().dir} />
        </Match>
        <Match when={errorOf()?.status === 401}>
          <Unauthorized dir={load().dir} error={errorOf()!} onRetry={() => setRetry(retry() + 1)} />
        </Match>
        <Match when={errorOf()?.status === 403}>
          <Forbidden dir={load().dir} />
        </Match>
        <Match when={errorOf()}>
          {(err) => <Failed dir={load().dir} error={err()} onRetry={() => setRetry(retry() + 1)} />}
        </Match>
        <Match when={entries().length === 0}>
          <Empty dir={load().dir} hiddenOff={!showHidden()} onShowHidden={() => setShowHidden(true)} />
        </Match>
        <Match when={view() === 'grid'}>
          <Grid {...viewProps} />
        </Match>
        <Match when={true}>
          <List {...viewProps} />
        </Match>
      </Switch>
      <Show when={load().status === 'ok' && entries().length > 0}>
        <div class="foot">
          <span>
            <kbd>j</kbd>
            <kbd>k</kbd> move
          </span>
          <span>
            <kbd>↵</kbd> open
          </span>
          <span>
            <kbd>h</kbd> up
          </span>
          <span>
            <kbd>/</kbd> search
          </span>
          <Show when={only()}>
            {(e) => (
              <span class="sp">
                {e().name}
                {e().isDir ? '' : ' · ' + formatSize(e().size)}
              </span>
            )}
          </Show>
          <Show when={selection().length > 1}>
            <span class="sp">{selection().length.toLocaleString()} selected</span>
          </Show>
        </div>
      </Show>
      <div class="sr" role="status">
        {announcement()}
      </div>
      <MenuHost />
      <EntryDialogs />
    </section>
  );
}
