// Which file is a folder's README, whether its panel is open, and a small cache of its text.
// No UI and no Markdown imports here: this module is part of the main bundle.
import { createSignal } from 'solid-js';
import { fetchText } from '../api/client';
import type { Entry } from '../api/types';
import { rawUrl } from '../app/router';

export type ReadmeFormat = 'markdown' | 'text';

export interface Readme {
  entry: Entry;
  format: ReadmeFormat;
}

/** Bigger READMEs are not fetched. About what GitHub shows. */
export const README_MAX = 512 * 1024;

/** Whole names, lowercase, in priority order. */
const NAMES: readonly { name: string; format: ReadmeFormat }[] = [
  { name: 'readme.md', format: 'markdown' },
  { name: 'readme.markdown', format: 'markdown' },
  { name: 'readme.mdx', format: 'markdown' },
  { name: 'readme.txt', format: 'text' },
  { name: 'readme', format: 'text' },
];

/**
 * The folder's README among `entries`, or null. Files only, whole name, any case. The first name in
 * priority order wins; names that differ only in case go to the one that sorts first as a plain string.
 */
export function findReadme(entries: readonly Entry[]): Readme | null {
  let best: { entry: Entry; format: ReadmeFormat; rank: number } | null = null;
  for (const entry of entries) {
    if (entry.isDir) continue;
    const lower = entry.name.toLowerCase();
    const rank = NAMES.findIndex((n) => n.name === lower);
    if (rank < 0) continue;
    if (!best || rank < best.rank || (rank === best.rank && entry.name < best.entry.name)) {
      best = { entry, format: NAMES[rank].format, rank };
    }
  }
  return best && { entry: best.entry, format: best.format };
}

// ---- collapse state ----

const KEY = 'serv:readme';

function load(): boolean {
  try {
    return localStorage.getItem(KEY) !== '0';
  } catch {
    return true;
  }
}

// Module signal: written from handlers, so ownedWrite keeps a write during a render legal too.
const [open, setOpenSignal] = createSignal(load(), { ownedWrite: true });

/** Whether the README panel is expanded. One setting for every folder. Reactive. */
export const readmeOpen = open;

export function setReadmeOpen(on: boolean) {
  setOpenSignal(on);
  try {
    localStorage.setItem(KEY, on ? '1' : '0');
  } catch {
    // storage full or blocked: the setting lasts for this page only
  }
}

// ---- text cache ----

/** The README is over `README_MAX`. The panel tells this apart from a failed fetch. */
export class ReadmeTooLarge extends Error {
  readonly size: number;
  constructor(size: number) {
    super(`README is ${size} bytes, over the ${README_MAX} byte limit`);
    this.name = 'ReadmeTooLarge';
    this.size = size;
  }
}

const CACHE_SIZE = 8;
// Insertion order is recency order: a hit is deleted and set again.
const cache = new Map<string, string>();

const keyOf = (e: Entry) => `${e.path}|${e.size}|${e.mtime}`;

/**
 * The README's text, from the raw file route. Cached by path, size and mtime, so a changed file
 * loads again. Failures are not cached. Rejects with `ReadmeTooLarge` over the cap, without a
 * request when the listing's size already says so.
 */
export async function loadReadme(entry: Entry, signal?: AbortSignal): Promise<string> {
  if (entry.size > README_MAX) throw new ReadmeTooLarge(entry.size);
  const key = keyOf(entry);
  const hit = cache.get(key);
  if (hit !== undefined) {
    cache.delete(key);
    cache.set(key, hit);
    return hit;
  }
  const text = await fetchText(rawUrl(entry.path), signal);
  if (text.length > README_MAX) throw new ReadmeTooLarge(text.length);
  cache.set(key, text);
  while (cache.size > CACHE_SIZE) cache.delete(cache.keys().next().value as string);
  return text;
}

/** Test hook: clears the cache and re-reads the persisted state. */
export function resetReadme() {
  cache.clear();
  setOpenSignal(load());
}
