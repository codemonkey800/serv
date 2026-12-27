// Extension points the write layer plugs into, so the browser itself knows nothing about writes.
import type { JSX } from '@solidjs/web';
import { createSignal, type Accessor } from 'solid-js';
import type { Entry, Op } from '../api/types';
import type { View } from './order';

/** What the mounted browser exposes: its folder, entries, selection, root element and a refresh. */
export interface BrowserHandle {
  /** The browsed folder, ending in `/`. */
  dir: Accessor<string>;
  /** Every entry in the loaded listing, unfiltered. Empty until it loads. */
  entries: Accessor<Entry[]>;
  /**
   * The caller's operations in the loaded folder. While another folder loads it keeps the previous
   * value, so write controls don't unmount on every navigation. Empty before the first listing and
   * after an error.
   */
  can: Accessor<readonly Op[]>;
  /** Entries in display order, after the type filter. */
  shown: Accessor<Entry[]>;
  /** The one selected entry when exactly one is selected, else undefined. */
  selected: Accessor<Entry | undefined>;
  /**
   * The picked entries in display order, else the cursor entry when it is shown and wasn't toggled
   * off, else none.
   */
  selection: Accessor<Entry[]>;
  /** Selects only `path` and moves the cursor there. */
  select: (path: string | null) => void;
  /** Picks exactly `paths`, leaving the cursor. Used after a batch. */
  setSelection: (paths: string[]) => void;
  view: Accessor<View>;
  /** The `.browser` section: the drop target. */
  root: HTMLElement;
  /** Refetches the current folder without the loading state, keeping the view in place. */
  refresh: () => Promise<void>;
}

/** Optional per-row additions. */
export interface RowSlot {
  /** Buttons for the list view's trailing actions column. */
  actions?: (entry: Entry) => JSX.Element;
  /** A right-click or long press on a row or tile, selected first, alone unless it is one of several selected. */
  contextMenu?: (entry: Entry, x: number, y: number) => void;
  /** True while this entry's name is being edited inline in the list view. */
  editing?: (path: string) => boolean;
  /** Replaces the name link while `editing` is true. */
  editor?: (entry: Entry) => JSX.Element;
  /** True when this entry's row or tile can be dragged. */
  draggable?: (entry: Entry) => boolean;
  /** True while a drag is over the entry at this path and a drop would land in it. */
  dropTarget?: (path: string) => boolean;
}

const [handle, setHandle] = createSignal<BrowserHandle | null>(null, { ownedWrite: true });
const [slot, setSlot] = createSignal<RowSlot | null>(null, { ownedWrite: true });

/** The mounted browser, or null. Reactive. */
export const browserHandle = handle;
/** The installed row slot, or null. Reactive. */
export const rowSlot = slot;

/** Called by the browser on mount. Returns the unregister function. */
export function registerBrowser(h: BrowserHandle): () => void {
  setHandle(() => h);
  return () => {
    if (handle() === h) setHandle(null);
  };
}

/** Installs row additions. Returns the uninstall function. */
export function setRowSlot(s: RowSlot): () => void {
  setSlot(() => s);
  return () => {
    if (slot() === s) setSlot(null);
  };
}
