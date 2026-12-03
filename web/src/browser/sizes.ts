import { createSignal } from 'solid-js';
import { folderSize } from '../api/client';
import { isAbort } from '../api/error';
import type { SizeResponse } from '../api/types';

type Fetcher = (path: string, signal: AbortSignal) => Promise<SizeResponse>;

interface Job {
  path: string;
  /** Rows currently showing this folder. */
  refs: number;
  ctrl?: AbortController;
}

/**
 * Folder sizes for rows on screen. A row calls `want` when it mounts and the returned release
 * when it unmounts. At most `limit` requests run at once; the rest wait in order. A folder that
 * scrolls away before its request finishes is dropped from the queue, or aborted. Results are
 * cached for the life of the page (or until `clear`).
 */
export class SizeQueue {
  private cache = new Map<string, SizeResponse | null>();
  private jobs = new Map<string, Job>();
  private waiting: Job[] = [];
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
    if (this.cache.has(path)) return () => {};
    let job = this.jobs.get(path);
    if (!job) {
      job = { path, refs: 0 };
      this.jobs.set(path, job);
      this.waiting.push(job);
    }
    job.refs++;
    const j = job;
    let released = false;
    queueMicrotask(() => this.pump());
    return () => {
      if (released) return;
      released = true;
      j.refs--;
      if (j.refs > 0 || this.jobs.get(j.path) !== j) return;
      this.jobs.delete(j.path);
      const i = this.waiting.indexOf(j);
      if (i >= 0) this.waiting.splice(i, 1);
      else j.ctrl?.abort();
    };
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
          this.cache.set(job.path, r);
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
