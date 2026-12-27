// The upload queue: XMLHttpRequest PUTs (fetch can't report upload progress), a few at a time,
// with cancel, retry and the 409 Overwrite / Skip / Keep both choice. Keep both is one more
// request with onConflict=rename: the server picks the free name.
import { createSignal } from 'solid-js';
import { encodePath, servUrl } from '../api/client';
import type { Entry, OnConflict } from '../api/types';
import { formatSize } from '../lib/format';
import type { PickedFile } from './drop';
import { newUploadToken, resumableSender, xhrWire } from './resumable';
import { DEFAULT_EXPIRY_MS, localUploadStore, uploadKey, type UploadStore } from './upload-store';

export type UploadStatus = 'waiting' | 'uploading' | 'done' | 'failed' | 'canceled' | 'skipped' | 'conflict';
export type Resolution = 'overwrite' | 'skip' | 'keep';

export interface UploadItem {
  readonly id: number;
  readonly file: Blob;
  /** Target folder, ending in `/`. */
  readonly dir: string;
  /** Whether `dir` allowed `delete` when the upload was queued, which Overwrite needs. */
  readonly canOverwrite: boolean;
  /** The name as picked or dropped, `/`-separated below `dir`. */
  readonly original: string;
  /** The name being sent: `original`, or the server's final name once Keep both has placed it. */
  name: string;
  size: number;
  loaded: number;
  status: UploadStatus;
  error?: string;
  /** How the server treats a taken name: `fail` unless the caller chose otherwise, then what the user picked. */
  onConflict: OnConflict;
  startedAt: number;
  entry?: Entry;
  /**
   * Names this upload's partial file on the server. Stays the same across Retry and Keep both,
   * unless another item takes the upload over.
   */
  token: string;
  /** How many times the upload has started. Above 0, the next start asks the server what it holds. */
  attempts: number;
  /** True while the sender waits to retry or resumes after a dropped connection. */
  resuming: boolean;
  /** The store key this item's token is remembered under, or null when it is not remembered. */
  storeKey: string | null;
  /** True when the token came from the store: an earlier page may have left bytes on the server. */
  resumed: boolean;
  /** Bytes the server already held when this start began. Part of `loaded`, not counted as sent. */
  base: number;
  /** `Date.now()` of the last save of this item's entry, 0 when never saved. */
  savedAt: number;
}

export interface SendRequest {
  dir: string;
  name: string;
  onConflict: OnConflict;
  file: Blob;
  /** The item's token, sent as `Upload-Token`. */
  token?: string;
  /** True when an earlier attempt may have left bytes on the server. */
  resume?: boolean;
}

/** One request in flight. `status` -1 means aborted, 0 means a network error. */
export interface Transfer {
  abort(): void;
  done: Promise<{ status: number; body: string }>;
}

export type Sender = (
  req: SendRequest,
  onProgress: (loaded: number) => void,
  /** `true` while the sender waits to retry or resumes, `false` once bytes flow again. */
  onState?: (resuming: boolean) => void,
  /** The bytes the server already held when a start with `resume` began. */
  onResumed?: (held: number) => void,
) => Transfer;

/** The upload URL from docs/api.md: the folder is a path, the name a fully encoded value. */
export function uploadUrl(dir: string, name: string, onConflict: OnConflict): string {
  return (
    servUrl(`/api/fs/upload?path=${encodePath(dir)}&name=${encodeURIComponent(name)}`) +
    (onConflict === 'fail' ? '' : `&onConflict=${onConflict}`)
  );
}

/** Sends one upload with XMLHttpRequest, with the write guard header. */
export const xhrSend: Sender = (req, onProgress) => {
  const xhr = new XMLHttpRequest();
  const done = new Promise<{ status: number; body: string }>((ok) => {
    xhr.onload = () => ok({ status: xhr.status, body: String(xhr.responseText ?? '') });
    xhr.onerror = () => ok({ status: 0, body: '' });
    xhr.onabort = () => ok({ status: -1, body: '' });
  });
  xhr.open('PUT', uploadUrl(req.dir, req.name, req.onConflict));
  xhr.setRequestHeader('X-Serv-Write', '1');
  xhr.setRequestHeader('Accept', 'application/json');
  if (xhr.upload) xhr.upload.onprogress = (e) => onProgress(e.loaded);
  xhr.send(req.file);
  return { abort: () => xhr.abort(), done };
};

/** The 413 message, naming the limit when the server has one. */
export function tooLargeMessage(max: number | null | undefined): string {
  return max != null ? `Too large. The upload limit is ${formatSize(max)}.` : 'Too large for this server.';
}

/** The server's message for a taken name. */
const FILE_EXISTS = 'the file already exists';

function serverMessage(body: string, status: number): string {
  try {
    const j = JSON.parse(body) as { message?: unknown };
    if (typeof j.message === 'string' && j.message) return j.message;
  } catch {
    // not JSON
  }
  return `HTTP ${status}`;
}

export interface QueueOptions {
  limit?: number;
  send?: Sender;
  maxUpload?: () => number | null | undefined;
  /** After each finished upload. */
  onDone?: (item: UploadItem) => void;
  /** After each failure, with the message shown on the item. */
  onError?: (item: UploadItem) => void;
  /**
   * Frees the partial an item left on the server: called, best effort, when an item that is not
   * in flight is skipped or canceled. Defaults to the resumable sender's `DELETE`, and to nothing
   * with a custom `send`.
   */
  discard?: (target: { dir: string; name: string; token: string }) => void | Promise<void>;
  /**
   * Where unfinished uploads are remembered. Default: `localUploadStore()` with the default sender,
   * none with a custom `send`. `null` turns it off.
   */
  store?: UploadStore | null;
  /** The signed-in user's name, `null` when anonymous. Part of the store key. */
  user?: () => string | null | undefined;
  /** The server's `uploadExpiry` in seconds. Unknown or not above 0 means 24 h. */
  uploadExpiry?: () => number | null | undefined;
}

export interface QueueStats {
  total: number;
  done: number;
  uploading: number;
  waiting: number;
  failed: number;
  /** Items that have started: done, failed, skipped, canceled or in flight. */
  started: number;
  bytes: number;
  loaded: number;
  /** Bytes per second since this batch began, 0 when idle. */
  speed: number;
  busy: boolean;
}

const OPEN: ReadonlySet<UploadStatus> = new Set(['waiting', 'uploading', 'conflict']);

/** The time between two saves of one entry while it uploads. A short upload expiry shortens it. */
export const TOUCH_MS = 60_000;

/** Bytes this page has put on the server for an item, leaving out what was there before it began. */
const sentBytes = (i: UploadItem) => (i.status === 'done' ? i.size : i.loaded) - i.base;

export class UploadQueue {
  items: UploadItem[] = [];
  readonly limit: number;
  private send: Sender;
  private transfers = new Map<number, Transfer>();
  private policy: Resolution | null = null;
  private nextId = 1;
  private batchStart = 0;
  private batchBase = 0;
  private pending = false;
  private store: UploadStore | null;
  /** Store key to the id of the item that holds it, so two items never share one entry. */
  private claims = new Map<string, number>();
  private pruned = false;
  /** Reactive version: read it to track changes. */
  readonly version: () => number;
  private setVersion: (f: (n: number) => number) => void;

  constructor(private opts: QueueOptions = {}) {
    this.limit = opts.limit ?? 3;
    this.send = opts.send ?? resumableSender();
    this.store = opts.store !== undefined ? opts.store : opts.send ? null : localUploadStore();
    const [v, setV] = createSignal(0, { ownedWrite: true });
    this.version = v;
    this.setVersion = setV;
  }

  private maxAgeMs(): number {
    const secs = this.opts.uploadExpiry?.();
    return typeof secs === 'number' && secs > 0 ? secs * 1000 : DEFAULT_EXPIRY_MS;
  }

  private touchMs(): number {
    return Math.min(TOUCH_MS, this.maxAgeMs() / 4);
  }

  /** The age that expires an entry. Its time can be one save behind the server's last bytes. */
  private keepMs(): number {
    return this.maxAgeMs() + this.touchMs();
  }

  /** Runs `use` on the store. A store that is off or throws changes nothing about the upload. */
  private withStore<T>(use: (s: UploadStore) => T): T | undefined {
    if (!this.store) return undefined;
    try {
      return use(this.store);
    } catch {
      return undefined;
    }
  }

  private remember(item: UploadItem, now = Date.now()) {
    const key = item.storeKey;
    if (!key || (this.claims.get(key) ?? item.id) !== item.id) return;
    this.claims.set(key, item.id);
    this.withStore((s) => s.save(key, item.token, now));
    item.savedAt = now;
  }

  /** Lets a later item with the same file use the key. */
  private release(item: UploadItem) {
    if (item.storeKey && this.claims.get(item.storeKey) === item.id) this.claims.delete(item.storeKey);
  }

  /**
   * Cuts an item off from an upload that another item now holds: its next start is a new one, not
   * remembered, and nothing done to it reaches the other's partial or entry.
   */
  private detach(item: UploadItem) {
    item.token = newUploadToken();
    item.storeKey = null;
    item.resumed = false;
    item.attempts = 0;
  }

  private forget(item: UploadItem) {
    const key = item.storeKey;
    if (!key) return;
    this.release(item);
    this.withStore((s) => s.remove(key, item.token));
  }

  /** Asks the server to drop what an item that isn't in flight left behind. Never throws. */
  private discard(item: UploadItem) {
    if (item.attempts === 0 && !item.resumed) return;
    const target = { dir: item.dir, name: item.name, token: item.token };
    try {
      const done = this.opts.discard ? this.opts.discard(target) : this.opts.send ? undefined : xhrWire.del(target);
      void Promise.resolve(done).catch(() => undefined);
    } catch {
      // best effort: the server expires it anyway
    }
  }

  private bump() {
    this.pending = false;
    this.setVersion((n) => n + 1);
  }

  /** Progress events come fast; coalesce them to a few renders per second. */
  private bumpSoon() {
    if (this.pending) return;
    this.pending = true;
    setTimeout(() => this.pending && this.bump(), 100);
  }

  get busy(): boolean {
    return this.items.some((i) => OPEN.has(i.status));
  }

  /** The first upload waiting on an Overwrite / Skip / Keep both answer. */
  get conflict(): UploadItem | undefined {
    return this.items.find((i) => i.status === 'conflict');
  }

  add(files: PickedFile[], dir: string, canOverwrite = false, onConflict: OnConflict = 'fail'): UploadItem[] {
    if (!files.length) return [];
    if (!this.busy) {
      this.batchStart = Date.now();
      this.batchBase = this.items.reduce((s, i) => s + sentBytes(i), 0);
      this.policy = null;
    }
    if (this.store && !this.pruned) {
      this.pruned = true;
      this.withStore((st) => st.prune(this.keepMs()));
    }
    const added = files.map<UploadItem>((f) => {
      const id = this.nextId++;
      const size = f.file.size;
      // A `Blob` that isn't a `File` has no `lastModified`, so it gets no key.
      const { lastModified } = f.file as File;
      const key = this.store ? uploadKey({ user: this.opts.user?.() ?? null, dir, name: f.name, size, lastModified }) : null;
      // The first item of a key holds it, until it fails and the file is picked again. Any other
      // item is its own upload, and is not remembered.
      const holder = key === null ? undefined : this.claims.get(key);
      const failed = holder === undefined ? undefined : this.items.find((i) => i.id === holder && i.status === 'failed');
      const storeKey = holder === undefined || failed ? key : null;
      // The token an earlier attempt used, so this one continues it.
      let earlier = failed?.token;
      if (failed) this.detach(failed);
      else if (storeKey) earlier = this.withStore((st) => st.load(storeKey, this.keepMs()))?.token;
      if (storeKey) this.claims.set(storeKey, id);
      return {
        id,
        file: f.file,
        dir,
        canOverwrite,
        original: f.name,
        name: f.name,
        size,
        loaded: 0,
        status: 'waiting',
        onConflict,
        startedAt: 0,
        token: earlier ?? newUploadToken(),
        attempts: 0,
        resuming: false,
        storeKey,
        resumed: earlier !== undefined,
        base: 0,
        savedAt: 0,
      };
    });
    this.items.push(...added);
    this.pump();
    this.bump();
    return added;
  }

  private pump() {
    while (this.transfers.size < this.limit) {
      const next = this.items.find((i) => i.status === 'waiting');
      if (!next) break;
      this.start(next);
    }
  }

  private start(item: UploadItem) {
    item.status = 'uploading';
    item.loaded = 0;
    item.base = 0;
    item.error = undefined;
    item.startedAt = Date.now();
    item.resuming = false;
    const resume = item.attempts > 0 || item.resumed;
    item.attempts++;
    this.remember(item);
    const req: SendRequest = {
      dir: item.dir,
      name: item.name,
      onConflict: item.onConflict,
      file: item.file,
      token: item.token,
      resume,
    };
    const t = this.send(
      req,
      (n) => {
        if (item.status !== 'uploading') return;
        item.loaded = Math.min(n, item.size);
        // The server can lose a partial mid-upload: what is sent again counts as sent.
        item.base = Math.min(item.base, item.loaded);
        const now = Date.now();
        if (item.storeKey && now - item.savedAt >= this.touchMs()) this.remember(item, now);
        this.bumpSoon();
      },
      (resuming) => {
        if (item.status !== 'uploading' || item.resuming === resuming) return;
        item.resuming = resuming;
        this.bump();
      },
      (held) => {
        if (item.status !== 'uploading') return;
        item.base = Math.min(held, item.size);
        this.bumpSoon();
      },
    );
    this.transfers.set(item.id, t);
    t.done.then(
      (r) => this.finish(item, t, r.status, r.body),
      () => this.finish(item, t, 0, ''),
    );
  }

  private finish(item: UploadItem, t: Transfer, status: number, body: string) {
    if (this.transfers.get(item.id) !== t) return;
    this.transfers.delete(item.id);
    item.resuming = false;
    if (item.status !== 'uploading') {
      // Canceled while in flight; its status is already set.
    } else if (status >= 200 && status < 300) {
      item.status = 'done';
      item.loaded = item.size;
      try {
        item.entry = JSON.parse(body) as Entry;
      } catch {
        item.entry = undefined;
      }
      if (item.onConflict === 'rename' && typeof item.entry?.name === 'string' && item.entry.name) {
        // The server picked the final name; show it, keeping any folders of the original.
        item.name = item.original.slice(0, item.original.lastIndexOf('/') + 1) + item.entry.name;
      }
      this.forget(item);
      this.opts.onDone?.(item);
    } else if (status === 409) {
      this.conflicted(item, body);
    } else if (status === -1) {
      // Not Cancel, which drops the transfer before aborting it: the browser ended the request,
      // as it may when the page is reloaded. The entry stays for the next page.
      item.status = 'canceled';
      this.release(item);
    } else {
      item.status = 'failed';
      item.loaded = 0;
      item.base = 0;
      item.error =
        status === 413
          ? tooLargeMessage(this.opts.maxUpload?.())
          : status === 0
            ? 'Network error. Check the connection and retry.'
            : serverMessage(body, status);
      this.opts.onError?.(item);
    }
    this.pump();
    this.bump();
  }

  private conflicted(item: UploadItem, body: string) {
    item.loaded = 0;
    item.base = 0;
    if (item.onConflict !== 'fail') {
      // Overwrite still conflicts (a folder holds the name) or Keep both ran out of numbers:
      // asking again can't help.
      item.status = 'failed';
      item.error = serverMessage(body, 409);
      // The server answers an Overwrite it won't allow as if none had been asked for. Say why.
      if (item.onConflict === 'overwrite' && item.error === FILE_EXISTS) {
        const folder = item.dir + item.name.slice(0, item.name.lastIndexOf('/') + 1);
        item.error = `${FILE_EXISTS}, and replacing it isn't allowed in ${folder}`;
      }
      this.opts.onError?.(item);
    } else if (this.policy) {
      this.apply(item, this.policy);
    } else {
      item.status = 'conflict';
    }
  }

  private apply(item: UploadItem, r: Resolution) {
    if (r === 'skip') {
      item.status = 'skipped';
      this.discard(item);
      this.forget(item);
      return;
    }
    item.onConflict = r === 'overwrite' ? 'overwrite' : 'rename';
    item.status = 'waiting';
  }

  /** Answers a 409. With `all`, the same answer goes to every other conflict in this batch. */
  resolve(id: number, r: Resolution, all = false) {
    const item = this.items.find((i) => i.id === id);
    if (!item || item.status !== 'conflict') return;
    this.apply(item, r);
    if (all) {
      this.policy = r;
      for (const i of this.items) if (i.status === 'conflict') this.apply(i, r);
    }
    this.pump();
    this.bump();
  }

  cancel(id: number) {
    const item = this.items.find((i) => i.id === id);
    // A failed item can be canceled too: it frees what it left on the server.
    if (!item || !(OPEN.has(item.status) || item.status === 'failed')) return;
    item.status = 'canceled';
    item.loaded = 0;
    item.base = 0;
    item.resuming = false;
    this.forget(item);
    const t = this.transfers.get(id);
    if (t) {
      this.transfers.delete(id);
      t.abort();
    } else {
      this.discard(item);
    }
    this.pump();
    this.bump();
  }

  cancelAll() {
    for (const i of this.items) {
      if (!OPEN.has(i.status)) continue;
      const inFlight = this.transfers.has(i.id);
      i.status = 'canceled';
      i.loaded = 0;
      i.base = 0;
      i.resuming = false;
      this.forget(i);
      if (!inFlight) this.discard(i);
    }
    const ts = [...this.transfers.values()];
    this.transfers.clear();
    ts.forEach((t) => t.abort());
    this.bump();
  }

  retry(id: number) {
    const item = this.items.find((i) => i.id === id);
    if (!item || !(item.status === 'failed' || item.status === 'canceled')) return;
    if (!this.busy) {
      this.batchStart = Date.now();
      this.batchBase = this.items.reduce((s, i) => s + sentBytes(i), 0);
    }
    item.status = 'waiting';
    item.error = undefined;
    const key = item.storeKey;
    if (key) {
      // Another item may have taken the file since the browser ended this one's request.
      if ((this.claims.get(key) ?? id) !== id) this.detach(item);
      // Held from now, not from the start: the item may wait, and the file be picked meanwhile.
      else this.claims.set(key, id);
    }
    this.pump();
    this.bump();
  }

  /** Drops every finished item. Open ones stay. */
  clear() {
    for (const i of this.items) {
      if (i.status !== 'failed') continue;
      this.discard(i);
      this.forget(i);
    }
    this.items = this.items.filter((i) => OPEN.has(i.status));
    this.bump();
  }

  stats(now = Date.now()): QueueStats {
    const s: QueueStats = {
      total: this.items.length,
      done: 0,
      uploading: 0,
      waiting: 0,
      failed: 0,
      started: 0,
      bytes: 0,
      loaded: 0,
      speed: 0,
      busy: false,
    };
    let sent = 0;
    for (const i of this.items) {
      sent += sentBytes(i);
      s.bytes += i.size;
      s.loaded += i.status === 'done' ? i.size : i.loaded;
      if (i.status === 'done') s.done++;
      else if (i.status === 'uploading') s.uploading++;
      else if (i.status === 'waiting' || i.status === 'conflict') s.waiting++;
      else if (i.status === 'failed') s.failed++;
      if (i.status !== 'waiting' && i.status !== 'conflict') s.started++;
    }
    s.busy = s.uploading + s.waiting > 0;
    const secs = (now - this.batchStart) / 1000;
    if (s.busy && secs > 0.25) s.speed = Math.max(0, (sent - this.batchBase) / secs);
    return s;
  }
}
