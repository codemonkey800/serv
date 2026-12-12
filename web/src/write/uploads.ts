// The upload queue: XMLHttpRequest PUTs (fetch can't report upload progress), a few at a time,
// with cancel, retry and the 409 Overwrite / Skip / Keep both choice. Keep both is one more
// request with onConflict=rename: the server picks the free name.
import { createSignal } from 'solid-js';
import { encodePath, servUrl } from '../api/client';
import type { Entry, OnConflict } from '../api/types';
import { formatSize } from '../lib/format';
import type { PickedFile } from './drop';
import { resumableSender, xhrWire } from './resumable';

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
  /** Names this upload's partial file on the server. Stays the same across Retry and Keep both. */
  readonly token: string;
  /** How many times the upload has started. Above 0, the next start asks the server what it holds. */
  attempts: number;
  /** True while the sender waits to retry or resumes after a dropped connection. */
  resuming: boolean;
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
) => Transfer;

/** A random token that fits the server's `[A-Za-z0-9._-]{1,64}`, also where `crypto.randomUUID` is missing (plain http). */
function newToken(): string {
  const c = globalThis.crypto;
  if (typeof c?.randomUUID === 'function') return c.randomUUID();
  return Array.from({ length: 4 }, () => Math.random().toString(36).slice(2, 10).padEnd(8, '0')).join('');
}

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
  /** Reactive version: read it to track changes. */
  readonly version: () => number;
  private setVersion: (f: (n: number) => number) => void;

  constructor(private opts: QueueOptions = {}) {
    this.limit = opts.limit ?? 3;
    this.send = opts.send ?? resumableSender();
    const [v, setV] = createSignal(0, { ownedWrite: true });
    this.version = v;
    this.setVersion = setV;
  }

  /** Asks the server to drop what an item that isn't in flight left behind. Never throws. */
  private discard(item: UploadItem) {
    if (item.attempts === 0) return;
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
      this.batchBase = this.items.reduce((s, i) => s + i.loaded, 0);
      this.policy = null;
    }
    const added = files.map<UploadItem>((f) => ({
      id: this.nextId++,
      file: f.file,
      dir,
      canOverwrite,
      original: f.name,
      name: f.name,
      size: f.file.size,
      loaded: 0,
      status: 'waiting',
      onConflict,
      startedAt: 0,
      token: newToken(),
      attempts: 0,
      resuming: false,
    }));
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
    item.error = undefined;
    item.startedAt = Date.now();
    item.resuming = false;
    const resume = item.attempts > 0;
    item.attempts++;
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
        this.bumpSoon();
      },
      (resuming) => {
        if (item.status !== 'uploading' || item.resuming === resuming) return;
        item.resuming = resuming;
        this.bump();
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
      this.opts.onDone?.(item);
    } else if (status === 409) {
      this.conflicted(item, body);
    } else if (status === -1) {
      item.status = 'canceled';
    } else {
      item.status = 'failed';
      item.loaded = 0;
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
    if (item.onConflict !== 'fail') {
      // Overwrite still conflicts (a folder holds the name) or Keep both ran out of numbers:
      // asking again can't help.
      item.status = 'failed';
      item.error = serverMessage(body, 409);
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
    item.resuming = false;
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
      i.resuming = false;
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
      this.batchBase = this.items.reduce((s, i) => s + i.loaded, 0);
    }
    item.status = 'waiting';
    item.error = undefined;
    this.pump();
    this.bump();
  }

  /** Drops every finished item. Open ones stay. */
  clear() {
    for (const i of this.items) if (i.status === 'failed') this.discard(i);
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
    for (const i of this.items) {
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
    if (s.busy && secs > 0.25) s.speed = Math.max(0, (s.loaded - this.batchBase) / secs);
    return s;
  }
}
