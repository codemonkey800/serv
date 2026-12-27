// Which menu is open. Rows, tiles, the folder and the keyboard ask for one here; `MenuHost` draws it.
import { createSignal } from 'solid-js';
import type { Entry } from '../api/types';
import type { MenuAnchor, MenuItem } from '../lib/menu';

export type MenuTarget =
  | {
      kind: 'entry';
      entry: Entry;
      where: 'browser' | 'search';
      /** The entry is in the browsed folder but not in its listing, so only `read` is assumed. */
      unlisted?: boolean;
    }
  | { kind: 'folder' };

export interface MenuRequest {
  target: MenuTarget;
  anchor: MenuAnchor;
  /** Runs when an item is picked, before its action. */
  onPick?: (item: MenuItem) => void;
}

const [request, setRequest] = createSignal<MenuRequest | null>(null, { ownedWrite: true });

/** The menu asked for, or null. Reactive. */
export const menuRequest = request;

/** Opens a menu, in place of any open one. */
export function openMenu(r: MenuRequest) {
  // A new object each time, so the host mounts a fresh menu even for the same request.
  setRequest({ ...r });
}

export function closeMenu() {
  setRequest(null);
}
