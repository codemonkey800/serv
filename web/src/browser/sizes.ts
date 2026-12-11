import { createSignal } from 'solid-js';
import { folderSize } from '../api/client';
import { isAbort } from '../api/error';
import type { SizeResponse } from '../api/types';

type Fetcher = (path: string, signal: AbortSignal) => Promise<SizeResponse>;

interface Job {
  path: string;
  ctrl?: AbortController;
}

/**
 * Folder sizes for rows on screen. A row calls `want` when it mounts and the returned release
 * when it unmounts. At most `limit` requests run at once; the rest wait in order. A folder that
 * scrolls away before its request finishes is dropped from the queue, or aborted. Results are
 * cached for the life of the page (or until `clear` or `forget`).
 */
export class SizeQueue {
  private cache = new Map<string, SizeResponse | null>();
  private jobs = new Map<string, Job>();
  private waiting: Job[] = [];
  /** Rows currently showing each folder, whether or not its size is cached yet. */
  private watchers = new Map<string, number>();
  private active = 0;
  private version: () => number;
  private bump: () => void;

  constructor(
    readonly limit = 4,
    private fetcher: Fetcher = folderSize,
  ) {
    const [v, setV] = createSignal(0, { ownedWrite: true });
    this.version = v;
    this.bump = () => setV((n) => n + 1);
  }

  /** Cached result. `undefined` while unknown, `null` when the request failed. Reactive. */
  get(path: string): SizeResponse | null | undefined {
    this.version();
    return this.cache.get(path);
  }

  /** Number of requests in flight. */
  get running() {
    return this.active;
  }

  want(path: string): () => void {
    this.watchers.set(path, (this.watchers.get(path) ?? 0) + 1);
    this.ensure(path);
    let released = false;
    return () => {
      if (released) return;
      released = true;
      const n = (this.watchers.get(path) ?? 1) - 1;
      if (n > 0) {
        this.watchers.set(path, n);
        return;
      }
      this.watchers.delete(path);
      this.drop(path);
    };
  }

  /** Queues a request for `path` unless its size is known or it is already queued. */
  private ensure(path: string) {
    if (this.cache.has(path) || this.jobs.has(path)) return;
    const job: Job = { path };
    this.jobs.set(path, job);
    this.waiting.push(job);
    queueMicrotask(() => this.pump());
  }

  /** Cancels the request for `path`: out of the queue, or aborted while running. */
  private drop(path: string) {
    const job = this.jobs.get(path);
    if (!job) return;
    this.jobs.delete(path);
    const i = this.waiting.indexOf(job);
    if (i >= 0) this.waiting.splice(i, 1);
    else job.ctrl?.abort();
  }

  private pump() {
    while (this.active < this.limit && this.waiting.length) {
      const job = this.waiting.shift()!;
      this.run(job);
    }
  }

  private run(job: Job) {
    this.active++;
    job.ctrl = new AbortController();
    this.fetcher(job.path, job.ctrl.signal)
      .then(
        (r) => {
          if (!job.ctrl?.signal.aborted) this.cache.set(job.path, r);
        },
        (e) => {
          if (!isAbort(e) && !job.ctrl?.signal.aborted) this.cache.set(job.path, null);
        },
      )
      .finally(() => {
        this.active--;
        if (this.jobs.get(job.path) === job) this.jobs.delete(job.path);
        this.bump();
        this.pump();
      });
  }

  clear() {
    this.cache.clear();
    this.bump();
  }

  /**
   * Drops the given folders' sizes because their contents changed. A row still showing one asks
   * for it again, so the number refreshes instead of staying stale.
   */
  forget(paths: Iterable<string>) {
    for (const p of paths) {
      this.cache.delete(p);
      this.drop(p);
      if (this.watchers.has(p)) this.ensure(p);
    }
    this.bump();
  }
}

export const sizes = new SizeQueue(4);

/** Thumbnail URLs that failed to load, so a tile shows its icon right away next time. */
const [failedVersion, bumpFailed] = createSignal(0, { ownedWrite: true });
const failed = new Set<string>();

export function thumbFailed(path: string): boolean {
  failedVersion();
  return failed.has(path);
}

export function markThumbFailed(path: string) {
  if (failed.has(path)) return;
  failed.add(path);
  bumpFailed((n) => n + 1);
}

/** Test hook. */
export function resetThumbFailures() {
  failed.clear();
  bumpFailed((n) => n + 1);
}
