import { createSignal } from 'solid-js';

const norm = (d: string) => (d.endsWith('/') ? d : d + '/');

// The last selected entry per folder, so coming back from a viewer or a subfolder restores it.
const remembered = new Map<string, string>();
const [selected, setSelectedSignal] = createSignal<string | null>(null, { ownedWrite: true });

/** Path of the selected entry in the browsed folder, or null. Reactive. */
export const selection = selected;

export function select(dir: string, path: string | null) {
  if (path == null) remembered.delete(norm(dir));
  else remembered.set(norm(dir), path);
  setSelectedSignal(path);
}

export function remember(dir: string, path: string) {
  remembered.set(norm(dir), path);
}

export function recall(dir: string): string | null {
  return remembered.get(norm(dir)) ?? null;
}

/**
 * When moving from `from` up to its ancestor `to`, the child of `to` that leads back to `from`.
 * `/a/b/c/` to `/a/` gives `/a/b/`. Null when `to` is not an ancestor.
 */
export function childToward(from: string, to: string): string | null {
  const f = norm(from);
  const t = norm(to);
  if (f === t || !f.startsWith(t)) return null;
  const rest = f.slice(t.length);
  return t + rest.slice(0, rest.indexOf('/') + 1);
}

/** Test hook. */
export function resetSelection() {
  remembered.clear();
  setSelectedSignal(null);
}
