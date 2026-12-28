import type { Entry } from '../../api/types';
import { extOf, kindOf } from '../../viewer/kind';

const COVER_NAMES = new Set(['cover', 'folder', 'front']);

/** The first entry named cover, folder or front (any case) with an image extension. */
export function findCover(entries: Entry[]): Entry | null {
  for (const e of entries) {
    if (e.isDir) continue;
    const ext = extOf(e.name);
    if (!ext) continue;
    const stem = e.name.slice(0, -(ext.length + 1)).toLowerCase();
    if (COVER_NAMES.has(stem) && kindOf(e.name) === 'image') return e;
  }
  return null;
}

/** A track's display title: its name without the extension. */
export function trackTitle(e: Entry): string {
  const ext = extOf(e.name);
  return ext && e.name.length > ext.length + 1 ? e.name.slice(0, -(ext.length + 1)) : e.name;
}
