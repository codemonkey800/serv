// mkdir, rename and delete against the browser: call the route, drop stale listings, refresh,
// and leave a sensible selection.
import { flush } from 'solid-js';
import { invalidate, listings } from '../api/cache';
import { encodePath, mkdir, remove, rename } from '../api/client';
import type { Entry } from '../api/types';
import type { BrowserHandle } from '../browser/hooks';
import { parentDir } from './names';

/** Drops the folder's cached listings. A changed folder also drops everything, since its subtree moved. */
export function invalidateAfter(dir: string, changedFolder = false) {
  if (changedFolder) listings.clear();
  else invalidate(dir);
}

/** Creates `name` in the browsed folder and selects it. JSON paths are percent-encoded (docs/api.md). */
export async function createFolder(h: BrowserHandle, name: string): Promise<Entry> {
  const dir = h.dir();
  const e = await mkdir(encodePath(dir), name);
  invalidateAfter(dir);
  if (h.dir() === dir) {
    await h.refresh();
    h.select(e.path);
  }
  return e;
}

/** Renames an entry of the browsed folder and keeps it selected under its new name. */
export async function renameEntry(h: BrowserHandle, entry: Entry, newName: string): Promise<Entry> {
  const dir = parentDir(entry.path);
  const e = await rename(encodePath(entry.path), newName);
  invalidateAfter(dir, entry.isDir);
  if (h.dir() === dir) {
    await h.refresh();
    h.select(e.path);
  }
  return e;
}

/**
 * Deletes an entry; folders go with `recursive: true`. The selection moves to the entry that
 * took its place in the list, or the one before it at the end.
 */
export async function deleteEntry(h: BrowserHandle, entry: Entry): Promise<void> {
  const dir = parentDir(entry.path);
  const before = h.shown();
  const at = before.findIndex((e) => e.path === entry.path);
  await remove(encodePath(entry.path), entry.isDir);
  invalidateAfter(dir, entry.isDir);
  if (h.dir() !== dir) return;
  await h.refresh();
  // Writes are batched; flush so the refreshed order is readable now.
  flush();
  const after = h.shown();
  if (!after.length) {
    h.select(null);
    return;
  }
  const next = after[Math.min(Math.max(at, 0), after.length - 1)];
  h.select(next.path);
}
