// Remembers the token of each unfinished upload in `localStorage`, so the same file queued again
// after a reload continues it. One key per upload, so two tabs uploading different files can't
// overwrite each other's entries. The server's `HEAD` stays the authority on what it holds: the
// time saved here only cleans up storage.
//
// Storage may be blocked, missing, full or hold anything. Nothing here throws.
import { prefix } from '../app/prefix';
import { UPLOAD_TOKEN_PATTERN } from './resumable';

export const STORE_PREFIX = 'serv:upload:';
/** Used when the server's `uploadExpiry` isn't known: its default, 24 h. */
export const DEFAULT_EXPIRY_MS = 24 * 60 * 60 * 1000;

/** What makes a file queued later the same upload. */
export interface UploadIdentity {
  /** The signed-in user's name, `null` for an anonymous caller. */
  user: string | null;
  /** Target folder as the API takes it, ending in `/`, without the path prefix. */
  dir: string;
  /** `/`-separated name below `dir`, as picked. */
  name: string;
  size: number;
  lastModified: number;
}

export interface StoredUpload {
  token: string;
  /** `Date.now()` when the entry was last saved. */
  at: number;
}

export interface UploadStore {
  /** The entry under `key` saved less than `maxAgeMs` ago. Removes an expired or malformed one. */
  load(key: string, maxAgeMs: number, now?: number): StoredUpload | null;
  /** False when the entry could not be stored. */
  save(key: string, token: string, now?: number): boolean;
  /** Removes the entry unless it holds another upload's token. */
  remove(key: string, token: string): void;
  /** Removes the expired and malformed entries of this path prefix. Returns how many. */
  prune(maxAgeMs: number, now?: number): number;
}

/** The storage key of an upload, or null for a file that is not remembered. */
export function uploadKey(id: UploadIdentity): string | null {
  if (!Number.isFinite(id.size) || id.size <= 0 || !Number.isFinite(id.lastModified)) return null;
  return STORE_PREFIX + JSON.stringify([prefix(), id.user, id.dir, id.name, id.size, id.lastModified]);
}

function parseJson(raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    return undefined;
  }
}

function parseEntry(raw: string): StoredUpload | null {
  const v = parseJson(raw) as { token?: unknown; at?: unknown } | null | undefined;
  if (typeof v?.token !== 'string' || !UPLOAD_TOKEN_PATTERN.test(v.token)) return null;
  if (typeof v.at !== 'number' || !Number.isFinite(v.at)) return null;
  return { token: v.token, at: v.at };
}

/** An `at` as far in the future as the expiry is as wrong as one that old. */
function isFresh(entry: StoredUpload, maxAgeMs: number, now: number): boolean {
  return Math.abs(now - entry.at) < maxAgeMs;
}

/** The store over `localStorage`. `storage` is read on every call: even reading it can throw. */
export function localUploadStore(storage: () => Storage | undefined = () => globalThis.localStorage): UploadStore {
  /** Runs `use` on the storage, or returns `fallback` when it is missing or throws. */
  const withStorage = <T>(fallback: T, use: (s: Storage) => T): T => {
    try {
      const s = storage();
      return s ? use(s) : fallback;
    } catch {
      return fallback;
    }
  };

  return {
    load: (key, maxAgeMs, now = Date.now()) =>
      withStorage<StoredUpload | null>(null, (s) => {
        const raw = s.getItem(key);
        if (raw === null) return null;
        const entry = parseEntry(raw);
        if (entry && isFresh(entry, maxAgeMs, now)) return entry;
        s.removeItem(key);
        return null;
      }),
    save: (key, token, now = Date.now()) =>
      withStorage(false, (s) => {
        s.setItem(key, JSON.stringify({ token, at: now }));
        return true;
      }),
    remove: (key, token) =>
      withStorage(undefined, (s) => {
        const raw = s.getItem(key);
        if (raw === null) return;
        const entry = parseEntry(raw);
        if (!entry || entry.token === token) s.removeItem(key);
      }),
    prune: (maxAgeMs, now = Date.now()) =>
      withStorage(0, (s) => {
        // Collected first: removing shifts the indexes.
        const keys = Array.from({ length: s.length }, (_, i) => s.key(i));
        let removed = 0;
        for (const key of keys) {
          if (!key?.startsWith(STORE_PREFIX)) continue;
          const id = parseJson(key.slice(STORE_PREFIX.length));
          if (Array.isArray(id)) {
            // Another instance on this origin: its own expiry decides.
            if (id[0] !== prefix()) continue;
            const raw = s.getItem(key);
            const entry = raw === null ? null : parseEntry(raw);
            if (entry && isFresh(entry, maxAgeMs, now)) continue;
          }
          s.removeItem(key);
          removed++;
        }
        return removed;
      }),
  };
}
