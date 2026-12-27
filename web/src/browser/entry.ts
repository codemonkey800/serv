// The actions on one entry and on the browsed folder, defined once: the context menu, the `⋯`
// button and the keys all run from here, as batch.ts does for a selection of several. The browser
// registers the ones that only read, at order 0, and the write layer adds the ones that change
// things, after them.
import { createSignal } from 'solid-js';
import type { Entry, Op } from '../api/types';
import type { IconName } from '../lib/icons';
import type { MenuChoice } from '../lib/menu';
import { batchKeys } from './batch';

/** Menu order. A separator is drawn where the group changes. */
const ENTRY_GROUPS = ['open', 'get', 'change', 'delete'] as const;
const FOLDER_GROUPS = ['new', 'get', 'view'] as const;

export type EntryGroup = (typeof ENTRY_GROUPS)[number];
export type FolderGroup = (typeof FOLDER_GROUPS)[number];

export interface EntryContext {
  /** The folder holding the entry, ending in `/`. */
  dir: string;
  entry: Entry;
  /** The caller's operations in `dir`. `['read']` when it isn't the browsed folder. */
  can: readonly Op[];
  where: 'browser' | 'search';
}

export interface FolderContext {
  /** The browsed folder, ending in `/`. */
  dir: string;
  can: readonly Op[];
  /** Its entries in display order, after the type filter. */
  shown: Entry[];
}

export interface Action<C, G> {
  id: string;
  label: string;
  icon: IconName;
  group: G;
  /** Shortcut hint shown beside the label. */
  kbd?: string;
  /** `useShortcut` specs that run it. */
  keys?: string[];
  danger?: boolean;
  /** When set, the menu asks which one in a submenu. */
  choices?: MenuChoice[];
  run(ctx: C, choice?: string): void;
}

export type EntryAction = Action<EntryContext, EntryGroup>;
export type FolderAction = Action<FolderContext, FolderGroup>;

function registry<C, G extends string>(groups: readonly G[]) {
  interface Registration {
    /** Returns only the actions the context allows. */
    provider: (ctx: C) => Action<C, G>[];
    order: number;
    keys: readonly string[];
  }
  const [all, setAll] = createSignal<readonly Registration[]>([], { ownedWrite: true });
  return {
    register(provider: Registration['provider'], order: number, keys: readonly string[] = []): () => void {
      const reg = { provider, order, keys };
      setAll((list) => [...list, reg].sort((a, b) => a.order - b.order));
      return () => setAll((list) => list.filter((r) => r !== reg));
    },
    /** By group, and within a group by the providers' order: the sort is stable. */
    actions: (ctx: C): Action<C, G>[] =>
      all()
        .flatMap((r) => r.provider(ctx))
        .sort((a, b) => groups.indexOf(a.group) - groups.indexOf(b.group)),
    keys: () => all().flatMap((r) => r.keys),
    reset: () => void setAll([]),
  };
}

const entries = registry<EntryContext, EntryGroup>(ENTRY_GROUPS);
const folders = registry<FolderContext, FolderGroup>(FOLDER_GROUPS);

/**
 * Adds a provider of entry actions, listed by `order`. `keys` lists the specs its actions may use,
 * so they can be bound before there is a context. Returns the unregister function.
 */
export const registerEntryActions = entries.register;
/** Every provider's actions for this entry, in menu order. Reactive. */
export const entryActions: (ctx: EntryContext) => EntryAction[] = entries.actions;
/** The same for the browsed folder. */
export const registerFolderActions = folders.register;
export const folderActions: (ctx: FolderContext) => FolderAction[] = folders.actions;

/** Every key a registration declared, batch ones included, each once. Reactive. */
export function actionKeys(): string[] {
  return [...new Set([...batchKeys(), ...entries.keys(), ...folders.keys()])];
}

/** What an action on `entry` runs with. Outside the browsed folder nothing is known past `read`. */
export function entryContext(
  browsed: { dir: string; can: readonly Op[] },
  entry: Entry,
  where: EntryContext['where'],
): EntryContext {
  // A folder's own path ends in `/`, which is not the one that ends its parent.
  const dir = entry.path.slice(0, entry.path.lastIndexOf('/', entry.path.length - 2) + 1);
  return { dir, entry, can: dir === browsed.dir ? browsed.can : ['read'], where };
}

/** Test hook. */
export function resetEntryActions() {
  entries.reset();
  folders.reset();
}
