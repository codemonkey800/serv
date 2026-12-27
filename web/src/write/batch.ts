// Runs one request per entry of a batch, a few at a time. A failure doesn't stop the rest, and a
// stop never aborts a request: an aborted write has an unknown outcome.

export type BatchStatus = 'ok' | 'failed' | 'skipped';

export interface BatchResult<T> {
  item: T;
  status: BatchStatus;
  /** What the worker rejected with, when `failed`. */
  error?: unknown;
}

export interface BatchOptions {
  concurrency?: number;
  /** Once aborted, nothing new starts. Workers already running finish. */
  signal?: AbortSignal;
  /** Called after each worker finishes, with how many have. */
  onProgress?: (done: number) => void;
}

/**
 * Calls `worker` for each item, starting them in order. Resolves with one result per item, in order,
 * and never rejects. Items not started because of an abort are `skipped`.
 */
export async function runBatch<T>(
  items: readonly T[],
  worker: (item: T) => Promise<unknown>,
  { concurrency = 4, signal, onProgress }: BatchOptions = {},
): Promise<BatchResult<T>[]> {
  const results = items.map((item): BatchResult<T> => ({ item, status: 'skipped' }));
  let next = 0;
  let done = 0;
  const lane = async () => {
    while (next < items.length && !signal?.aborted) {
      const r = results[next++];
      try {
        await worker(r.item);
        r.status = 'ok';
      } catch (error) {
        r.status = 'failed';
        r.error = error;
      }
      onProgress?.(++done);
    }
  };
  await Promise.all(Array.from({ length: Math.min(concurrency, items.length) }, lane));
  return results;
}
