// mkdir, rename, move and delete against the browser: call the route, drop stale listings, refresh,
// and leave a sensible selection.
import { flush } from 'solid-js';
import { invalidate, listings } from '../api/cache';
import { encodePath, mkdir, move, remove, rename } from '../api/client';
import type { Entry } from '../api/types';
import type { BrowserHandle } from '../browser/hooks';
import { sizes } from '../browser/sizes';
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
 * Refreshes the browsed folder after `entry` left it and selects the entry that took its place
 * in the list, or the one before it at the end. `at` is the entry's index before the change.
 */
async function refreshAfterRemoval(h: BrowserHandle, at: number): Promise<void> {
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

/**
 * Deletes an entry; folders go with `recursive: true`. The selection moves to the entry that
 * took its place in the list, or the one before it at the end. `trash` says the user was told
 * the entry goes to the trash.
 */
export async function deleteEntry(h: BrowserHandle, entry: Entry, trash = false): Promise<void> {
  const dir = parentDir(entry.path);
  const at = h.shown().findIndex((e) => e.path === entry.path);
  await remove(encodePath(entry.path), entry.isDir, trash);
  invalidateAfter(dir, entry.isDir);
  if (h.dir() !== dir) return;
  await refreshAfterRemoval(h, at);
}

/** `dir` and every folder above it, as the folder paths the size cache is keyed by. */
function withAncestors(dir: string): string[] {
  const parts = dir.split('/').filter(Boolean);
  return ['/', ...parts.map((_, i) => '/' + parts.slice(0, i + 1).join('/') + '/')];
}

/**
 * Moves an entry into the folder `destDir`, keeping its name. In the source folder the selection
 * goes to the entry that took its place when the moved entry was the selected one, and otherwise
 * stays where it is; in the destination the moved entry is selected.
 */
export async function moveEntry(h: BrowserHandle, entry: Entry, destDir: string): Promise<Entry> {
  const dir = parentDir(entry.path);
  const at = h.shown().findIndex((e) => e.path === entry.path);
  const wasSelected = h.selected()?.path === entry.path;
  const e = await move(encodePath(entry.path), encodePath(destDir));
  if (entry.isDir) listings.clear();
  else {
    invalidate(dir);
    invalidate(destDir);
  }
  // The folders on both sides, and the ones above them, hold different amounts now.
  sizes.forget(new Set([...withAncestors(dir), ...withAncestors(destDir)]));
  if (h.dir() === dir) {
    if (wasSelected) await refreshAfterRemoval(h, at);
    else await h.refresh();
  } else if (h.dir() === destDir) {
    await h.refresh();
    h.select(e.path);
  }
  return e;
}
