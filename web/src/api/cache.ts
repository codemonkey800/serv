import { fetchList } from './client';
import type { Listing } from './types';

const norm = (dir: string) => (dir.endsWith('/') ? dir : dir + '/');

/** LRU of folder listings, keyed by folder and the `hidden` flag. */
export class ListingCache {
  private map = new Map<string, Listing>();
  private invalidated = new Set<(dir?: string) => void>();
  constructor(readonly capacity = 20) {}

  private key(dir: string, hidden: boolean) {
    return `${norm(dir)}|${hidden ? 1 : 0}`;
  }

  get size() {
    return this.map.size;
  }

  /** Returns a cached listing and marks it most recently used. */
  get(dir: string, hidden = false): Listing | undefined {
    const k = this.key(dir, hidden);
    const v = this.map.get(k);
    if (v) {
      this.map.delete(k);
      this.map.set(k, v);
    }
    return v;
  }

  set(dir: string, hidden: boolean, listing: Listing) {
    const k = this.key(dir, hidden);
    this.map.delete(k);
    this.map.set(k, listing);
    while (this.map.size > this.capacity) {
      const oldest = this.map.keys().next().value;
      if (oldest === undefined) break;
      this.map.delete(oldest);
    }
  }

  /** Watches a folder and also hears when the whole cache is cleared. */
  onInvalidate(dir: string, callback: () => void) {
    const folder = norm(dir);
    const listener = (changed?: string) => {
      if (changed === undefined || changed === folder) callback();
    };
    this.invalidated.add(listener);
    return () => this.invalidated.delete(listener);
  }

  /** Drops a folder's listings (both hidden variants). */
  invalidate(dir: string) {
    const d = norm(dir);
    this.map.delete(`${d}|0`);
    this.map.delete(`${d}|1`);
    for (const listener of this.invalidated) listener(d);
  }

  clear() {
    this.map.clear();
    for (const listener of this.invalidated) listener();
  }
}

export const listings = new ListingCache(20);

export const invalidate = (dir: string) => listings.invalidate(dir);

/** Listing for a folder, from the cache when present. */
export async function list(
  dir: string,
  opts: { hidden?: boolean } = {},
  signal?: AbortSignal,
  cache: ListingCache = listings,
): Promise<Listing> {
  const hidden = !!opts.hidden;
  const hit = cache.get(dir, hidden);
  if (hit) return hit;
  let valid = true;
  const unwatch = cache.onInvalidate(dir, () => (valid = false));
  try {
    const fresh = await fetchList(dir, { hidden }, signal);
    if (valid && !signal?.aborted) cache.set(dir, hidden, fresh);
    return fresh;
  } finally {
    unwatch();
  }
}
