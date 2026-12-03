import type { Entry, ZipEntry } from '../api/types';
import { orderEntries, sortEntries, type Order } from '../browser/order';
import { mimeOf } from './kind';

/**
 * A folder's files in the browser's order. When the browser's type filter would hide the current
 * file, the filter is dropped so the file still has neighbours.
 */
export function folderSiblings(entries: readonly Entry[], order: Order, currentPath: string): Entry[] {
  let files = orderEntries(entries, order).filter((e) => !e.isDir);
  if (order.filter !== 'all' && !files.some((e) => e.path === currentPath)) {
    files = sortEntries(entries, order.sort).filter((e) => !e.isDir);
  }
  return files;
}

/** Keeps only files of `current`'s kind when `sameType` is on. */
export function sameTypeFilter(sibs: readonly Entry[], current: Entry, sameType: boolean): Entry[] {
  return sameType ? sibs.filter((e) => e.kind === current.kind) : sibs.slice();
}

/** A zip entry as an Entry. Its `path` is the entry name inside the archive. */
export function zipToEntry(z: ZipEntry): Entry {
  return {
    name: z.name,
    path: z.entry,
    kind: z.kind,
    mime: mimeOf(z.name),
    size: z.size,
    mtime: z.mtime,
    isDir: z.isDir,
    isSymlink: false,
    hidden: z.name.startsWith('.'),
  };
}

/** Folder part of a zip entry name: `a/b/c.txt` gives `a/b/`; a root entry gives ''. */
export function zipPrefix(entry: string): string {
  return entry.slice(0, entry.lastIndexOf('/') + 1);
}

/** The index `delta` steps from `i` in a list of `n`, wrapping. `wrapped` is set when it did. */
export function stepIndex(i: number, delta: number, n: number): { index: number; wrapped: boolean } {
  const j = i + delta;
  if (j >= n) return { index: 0, wrapped: true };
  if (j < 0) return { index: n - 1, wrapped: true };
  return { index: j, wrapped: false };
}
