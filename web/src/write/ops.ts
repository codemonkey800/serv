// mkdir, rename, move, copy and delete against the browser: call the route, drop stale listings, refresh,
// and leave a sensible selection.
import { flush } from 'solid-js';
import { invalidate, listings } from '../api/cache';
import { copy, encodePath, mkdir, move, remove, rename } from '../api/client';
import type { CopyResult, Entry } from '../api/types';
import type { BrowserHandle } from '../browser/hooks';
import { sizes } from '../browser/sizes';
import { runBatch, type BatchOptions, type BatchResult } from './batch';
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

/**
 * Renames an entry of the browsed folder and keeps it selected under its new name. When other
 * entries are selected (a row's own button leaves them be) they stay so.
 */
export async function renameEntry(h: BrowserHandle, entry: Entry, newName: string): Promise<Entry> {
  const dir = parentDir(entry.path);
  // Read before the refresh, which drops the old path from the selection.
  const selected = h.selection().map((s) => s.path);
  const e = await rename(encodePath(entry.path), newName);
  invalidateAfter(dir, entry.isDir);
  if (h.dir() !== dir) return e;
  await h.refresh();
  if (h.dir() !== dir) return e;
  flush();
  if (selected.every((p) => p === entry.path)) h.select(e.path);
  else if (selected.includes(entry.path)) {
    h.select(e.path);
    h.setSelection(selected.map((p) => (p === entry.path ? e.path : p)));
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
  selectAt(h, at);
}

/** Selects the entry at `at` in the list, or the last one when the list is now shorter. */
function selectAt(h: BrowserHandle, at: number): void {
  const after = h.shown();
  if (!after.length) {
    h.select(null);
    return;
  }
  const next = after[Math.min(Math.max(at, 0), after.length - 1)];
  h.select(next.path);
}

/**
 * Forgets the folder sizes a delete in `dir` made stale. `tried` are the entries a request was sent
 * for: a recursive delete that failed may still have removed part of its folder. Call it after the
 * refresh, so a deleted folder's row is gone and its size isn't asked for again.
 */
function forgetDeletedSizes(dir: string, tried: readonly Entry[]): void {
  const folders = tried.filter((e) => e.isDir);
  sizes.forget(new Set([...withAncestors(dir), ...folders.map((e) => e.path)]));
}

/**
 * Deletes an entry; folders go with `recursive: true`. When it was the selected one, the selection
 * moves to the entry that took its place in the list, or the one before it at the end, and otherwise
 * stays where it is. `trash` says the user was told the entry goes to the trash.
 */
export async function deleteEntry(h: BrowserHandle, entry: Entry, trash = false): Promise<void> {
  const dir = parentDir(entry.path);
  const at = h.shown().findIndex((e) => e.path === entry.path);
  const wasSelected = h.selected()?.path === entry.path;
  try {
    await remove(encodePath(entry.path), entry.isDir, trash);
  } catch (e) {
    invalidateAfter(dir, entry.isDir);
    forgetDeletedSizes(dir, [entry]);
    throw e;
  }
  invalidateAfter(dir, entry.isDir);
  if (h.dir() === dir) {
    if (wasSelected) await refreshAfterRemoval(h, at);
    else {
      await h.refresh();
      flush();
    }
  }
  forgetDeletedSizes(dir, [entry]);
}

/** `dir` and every folder above it, as the folder paths the size cache is keyed by. */
export function withAncestors(dir: string): string[] {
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

/**
 * Copies `entry` into the folder `destDir`, under a numbered name when `numbered` and its own is
 * taken. When `destDir` is the browsed folder the copy is selected there. A copy that failed or was
 * stopped may have made part of it, so the folder is refreshed either way.
 */
export async function copyEntry(
  h: BrowserHandle,
  entry: Entry,
  destDir: string,
  opts: { numbered?: boolean; signal?: AbortSignal } = {},
): Promise<CopyResult> {
  let made: CopyResult | undefined;
  try {
    made = await copy(
      encodePath(entry.path),
      encodePath(destDir),
      { onConflict: opts.numbered ? 'rename' : 'fail' },
      opts.signal,
    );
    return made;
  } finally {
    invalidateAfter(destDir, entry.isDir);
    sizes.forget(withAncestors(destDir));
    if (h.dir() === destDir) {
      await h.refresh();
      if (made && h.dir() === destDir) h.select(made.entry.path);
    }
  }
}

/**
 * One refresh of `dir` after a batch on its entries. What failed or didn't run stays selected. After
 * a full success the selection goes to the entry that took the first one's place, at `at`.
 */
async function refreshAfterBatch(h: BrowserHandle, dir: string, at: number, results: BatchResult<Entry>[]) {
  if (h.dir() !== dir) return;
  await h.refresh();
  if (h.dir() !== dir) return;
  flush();
  const left = new Set(results.filter((r) => r.status !== 'ok').map((r) => r.item.path));
  const stay = h.shown().flatMap((e) => (left.has(e.path) ? [e.path] : []));
  if (!stay.length) {
    selectAt(h, at);
    return;
  }
  // The cursor's entry may be gone, so it goes to one that stayed.
  h.select(stay[0]);
  h.setSelection(stay);
}

const movedAFolder = (results: BatchResult<Entry>[]) => results.some((r) => r.status === 'ok' && r.item.isDir);

/**
 * Deletes several entries of one folder, each with its own request, so with `--trash` each is its
 * own trash item. `entries` are in display order and not empty.
 */
export async function deleteEntries(
  h: BrowserHandle,
  entries: readonly Entry[],
  trash = false,
  opts?: BatchOptions,
): Promise<BatchResult<Entry>[]> {
  const dir = parentDir(entries[0].path);
  const at = h.shown().findIndex((e) => e.path === entries[0].path);
  const results = await runBatch(entries, (e) => remove(encodePath(e.path), e.isDir, trash), opts);
  const tried = results.filter((r) => r.status !== 'skipped').map((r) => r.item);
  // A folder that failed counts too: its delete may have got part of the way.
  invalidateAfter(dir, tried.some((e) => e.isDir));
  await refreshAfterBatch(h, dir, at, results);
  forgetDeletedSizes(dir, tried);
  return results;
}

/** Moves several entries of one folder into `destDir`. `entries` are in display order and not empty. */
export async function moveEntries(
  h: BrowserHandle,
  entries: readonly Entry[],
  destDir: string,
  opts?: BatchOptions,
): Promise<BatchResult<Entry>[]> {
  const dir = parentDir(entries[0].path);
  const at = h.shown().findIndex((e) => e.path === entries[0].path);
  const results = await runBatch(entries, (e) => move(encodePath(e.path), encodePath(destDir)), opts);
  if (movedAFolder(results)) listings.clear();
  else {
    invalidate(dir);
    invalidate(destDir);
  }
  sizes.forget(new Set([...withAncestors(dir), ...withAncestors(destDir)]));
  if (h.dir() === destDir) await h.refresh();
  else await refreshAfterBatch(h, dir, at, results);
  return results;
}
