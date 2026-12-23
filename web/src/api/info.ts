import { createSignal } from 'solid-js';
import { fetchInfo } from './client';
import type { Info } from './types';

let pending: Promise<Info> | undefined;
const [current, setCurrent] = createSignal<Info | undefined>(undefined);

/** The loaded info, or undefined until `info()` resolves. Reactive. */
export const currentInfo = current;

/**
 * Fetches /__serv/api/info once and caches it. The request is shared, so it is not tied to any
 * caller's AbortSignal. A failure is not cached, so the next call retries.
 */
export function info(): Promise<Info> {
  pending ??= fetchInfo().then(
    (i) => {
      setCurrent(i);
      return i;
    },
    (e) => {
      pending = undefined;
      throw e;
    },
  );
  return pending;
}

/** Fetches info again, for when the server turns out to have changed since the page loaded it. */
export function refreshInfo(): Promise<Info> {
  pending = undefined;
  return info();
}

/** Test hook. */
export function resetInfo() {
  pending = undefined;
  setCurrent(undefined);
}
