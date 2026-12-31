// The actions on a selection of several entries, defined once: the selection bar and the batch
// context menu both render from here. The browser registers the ones that only read, at order 0,
// and the write layer adds the ones that change things, after them.
import { createSignal } from 'solid-js';
import type { Entry, Op } from '../api/types';
import type { IconName } from '../lib/icons';

export interface BatchContext {
  /** The folder holding every entry, ending in `/`. */
  dir: string;
  entries: Entry[];
  /** The caller's operations in the folder. */
  can: readonly Op[];
}

export interface BatchChoice {
  id: string;
  label: string;
  hint?: string;
}

export interface BatchAction {
  /** `download`, `save-photos`, `copy-command`, `move` or `delete`. */
  id: string;
  label: string;
  icon: IconName;
  kbd?: string;
  /** `useShortcut` specs that run it on a selection of several. */
  keys?: string[];
  danger?: boolean;
  /** When set, the UI asks which one: a popover in the bar, a group in a menu. */
  choices?: BatchChoice[];
  run(ctx: BatchContext, choice?: string): void;
}

/** Returns only the actions `ctx.can` allows. */
export type BatchProvider = (ctx: BatchContext) => BatchAction[];

interface Registration {
  provider: BatchProvider;
  order: number;
  keys: readonly string[];
}

const [registry, setRegistry] = createSignal<readonly Registration[]>([], { ownedWrite: true });

/**
 * Adds a provider, listed by `order`. `keys` lists the specs its actions may use, so they can be
 * bound before there is a context. Returns the unregister function.
 */
export function registerBatchActions(provider: BatchProvider, order: number, keys: readonly string[] = []): () => void {
  const reg = { provider, order, keys };
  setRegistry((all) => [...all, reg].sort((a, b) => a.order - b.order));
  return () => setRegistry((all) => all.filter((r) => r !== reg));
}

/** Every provider's actions for this selection. Reactive. */
export function batchActions(ctx: BatchContext): BatchAction[] {
  return registry().flatMap((r) => r.provider(ctx));
}

/** Every key a registration declared. Reactive. */
export function batchKeys(): string[] {
  return registry().flatMap((r) => r.keys);
}

/** Test hook. */
export function resetBatchActions() {
  setRegistry([]);
}
