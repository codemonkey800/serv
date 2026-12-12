import { UI_HEADERS } from '../api/client';
import type { Entry, EntryKind } from '../api/types';

const TEXT_KINDS: ReadonlySet<EntryKind> = new Set(['markdown', 'code', 'text', 'csv', 'json']);
const TEXT_CAP = 8;
/** Text files larger than this aren't preloaded; the viewer fetches them itself on demand. */
export const TEXT_PRELOAD_MAX = 2 * 1024 * 1024;
const textCache = new Map<string, Promise<string>>();

/** A text body fetched ahead of time, if the frame preloaded it. Text viewers can await it. */
export function preloadedText(url: string): Promise<string> | undefined {
  return textCache.get(url);
}

/** Drops a preloaded body, once the file behind it has been saved. */
export function forgetPreloaded(url: string) {
  textCache.delete(url);
}

/** Test hook. */
export function clearPreloads() {
  textCache.clear();
}

function preloadText(url: string): Promise<void> {
  let p = textCache.get(url);
  if (!p) {
    p = fetch(url, { headers: UI_HEADERS }).then((r) => {
      if (!r.ok) throw new Error(`status ${r.status}`);
      return r.text();
    });
    // A failed fetch is dropped, so the viewer fetches it again itself.
    p.catch(() => textCache.delete(url));
    textCache.set(url, p);
    while (textCache.size > TEXT_CAP) {
      const oldest = textCache.keys().next().value;
      if (oldest === undefined) break;
      textCache.delete(oldest);
    }
  }
  return p.then(
    () => {},
    () => {},
  );
}

function preloadImage(url: string): Promise<void> {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = img.onerror = () => resolve();
    img.src = url;
  });
}

function preloadMedia(url: string, host: HTMLElement): Promise<void> {
  return new Promise((resolve) => {
    const v = document.createElement('video');
    v.preload = 'metadata';
    v.muted = true;
    v.hidden = true;
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      resolve();
    };
    v.addEventListener('loadedmetadata', finish);
    v.addEventListener('error', finish);
    // Don't hold the previous file's preload back on a slow server.
    setTimeout(finish, 3000);
    v.src = url;
    host.appendChild(v);
  });
}

/**
 * Warms the cache for one file. Resolves when it is loaded or failed; kinds that aren't preloaded
 * resolve at once, as do text files over `TEXT_PRELOAD_MAX`. Media elements go into `host`, which the caller empties.
 */
export function preload(e: Entry, url: string, host: HTMLElement): Promise<void> {
  if (e.kind === 'image') return preloadImage(url);
  if (e.kind === 'video' || e.kind === 'audio') return preloadMedia(url, host);
  if (TEXT_KINDS.has(e.kind) && e.size <= TEXT_PRELOAD_MAX) return preloadText(url);
  return Promise.resolve();
}
