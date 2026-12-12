// The resumable upload sender. It speaks the PATCH scheme of docs/api.md (`Upload-Offset`,
// `Upload-Length`, `Upload-Token`) on the API door: it sends the rest of the file in one PATCH,
// and when the connection drops, a laptop sleeps or a proxy answers 502/503/504 it waits, asks
// the server how many bytes it holds (HEAD) and sends only what is missing. A 409 carries the
// server's real offset, so two tabs or a zombie request just re-sync.
//
// Only types come from `uploads.ts`, so the queue can import this file without a cycle.
import { encodePath, servUrl } from '../api/client';
import type { OnConflict } from '../api/types';
import type { SendRequest, Transfer } from './uploads';

/** What the queue hands the sender: the plain request plus the identity of the upload. */
export interface ResumableRequest extends SendRequest {
  /** Random per queue item. Part of the partial file's identity on the server. */
  token?: string;
  /** True when an earlier attempt of this item may have left bytes on the server: ask first. */
  resume?: boolean;
}

/** `onState(true)` while the sender is waiting to retry or resuming, `onState(false)` once bytes flow again. */
export type ResumableSender = (
  req: ResumableRequest,
  onProgress: (loaded: number) => void,
  onState?: (resuming: boolean) => void,
) => Transfer;

/** `status` 0 is a network error, -1 an abort. `offset` is the `Upload-Offset` response header, if any. */
export interface WireResult {
  status: number;
  body: string;
  offset: number | null;
}

export interface WireCall {
  abort(): void;
  done: Promise<WireResult>;
}

export interface WireTarget {
  dir: string;
  name: string;
  token?: string;
}

export interface PatchArgs extends WireTarget {
  onConflict: OnConflict;
  /** Position in the file of the first byte of `body`. */
  offset: number;
  /** Size of the whole file. */
  length: number;
  body: Blob;
}

/** The three requests the sender makes. Tests replace it. */
export interface Wire {
  /** `onProgress` gets the bytes of `body` sent so far. */
  patch(a: PatchArgs, onProgress: (sent: number) => void): WireCall;
  head(a: WireTarget): WireCall;
  del(a: WireTarget): Promise<void>;
}

export interface ResumableOptions {
  wire?: Wire;
  /** Waits `ms`. Injectable so tests need no real time. */
  sleep?: (ms: number) => Promise<void>;
  /** Abort a PATCH that has sent nothing for this long while bytes remain. Default 30 s. */
  stallMs?: number;
  /** Failures in a row, with no progress, before the error goes to the queue. Default 10. */
  maxFailures?: number;
}

/** Seconds to wait after the 1st, 2nd, ... failure in a row; the last value repeats. */
export const BACKOFF_SECONDS = [1, 2, 4, 8, 15, 30];
export const STALL_MS = 30_000;
export const MAX_FAILURES = 10;
/** Consecutive 409s with an offset the sender follows before it hands the 409 to the queue. */
export const MAX_RESYNCS = 5;

const TRANSIENT: ReadonlySet<number> = new Set([0, 408, 429, 502, 503, 504]);

function route(t: WireTarget): string {
  return servUrl(`/api/fs/upload?path=${encodePath(t.dir)}&name=${encodeURIComponent(t.name)}`);
}

function parseOffset(v: string | null): number | null {
  return v != null && /^\d+$/.test(v.trim()) ? Number(v.trim()) : null;
}

function xhrCall(
  method: string,
  url: string,
  headers: Record<string, string>,
  body: Blob | undefined,
  onProgress?: (sent: number) => void,
): WireCall {
  const xhr = new XMLHttpRequest();
  const done = new Promise<WireResult>((ok) => {
    xhr.onload = () =>
      ok({
        status: xhr.status,
        body: String(xhr.responseText ?? ''),
        offset: parseOffset(xhr.getResponseHeader('Upload-Offset')),
      });
    xhr.onerror = () => ok({ status: 0, body: '', offset: null });
    xhr.onabort = () => ok({ status: -1, body: '', offset: null });
  });
  xhr.open(method, url);
  xhr.setRequestHeader('X-Serv-Write', '1');
  xhr.setRequestHeader('Accept', 'application/json');
  for (const [k, v] of Object.entries(headers)) xhr.setRequestHeader(k, v);
  if (onProgress && xhr.upload) xhr.upload.onprogress = (e) => onProgress(e.loaded);
  xhr.send(body);
  return { abort: () => xhr.abort(), done };
}

function tokenHeader(t: WireTarget): Record<string, string> {
  return t.token ? { 'Upload-Token': t.token } : {};
}

/** The default wire: XMLHttpRequest, because fetch can't report upload progress. */
export const xhrWire: Wire = {
  patch(a, onProgress) {
    const conflict = a.onConflict === 'fail' ? '' : `&onConflict=${a.onConflict}`;
    return xhrCall(
      'PATCH',
      route(a) + conflict,
      { 'Upload-Offset': String(a.offset), 'Upload-Length': String(a.length), ...tokenHeader(a) },
      a.body,
      onProgress,
    );
  },
  head(a) {
    return xhrCall('HEAD', route(a), tokenHeader(a), undefined);
  },
  async del(a) {
    await xhrCall('DELETE', route(a), tokenHeader(a), undefined).done;
  },
};

const realSleep = (ms: number) => new Promise<void>((ok) => setTimeout(ok, ms));

const fail = (message: string): WireResult => ({ status: 400, body: JSON.stringify({ message }), offset: null });

/** Builds a sender that retries and resumes. Use it as the queue's `send`. */
export function resumableSender(opts: ResumableOptions = {}): ResumableSender {
  const wire = opts.wire ?? xhrWire;
  const sleep = opts.sleep ?? realSleep;
  const stallMs = opts.stallMs ?? STALL_MS;
  const maxFailures = opts.maxFailures ?? MAX_FAILURES;

  return (req, onProgress, onState) => {
    const size = req.file.size;
    const target: WireTarget = { dir: req.dir, name: req.name, token: req.token };
    let aborted = false;
    let resuming = false;
    let offset = 0;
    let failures = 0;
    let resyncs = 0;
    let current: WireCall | null = null;
    let wake: (() => void) | null = null;

    const setResuming = (v: boolean) => {
      if (resuming === v) return;
      resuming = v;
      onState?.(v);
    };

    /** Moves to the server's offset; progress made since the last failure clears the failure count. */
    const advance = (to: number) => {
      if (to > offset) failures = 0;
      offset = to;
      onProgress(Math.min(offset, size));
    };

    /** Waits for the backoff, an `online` event or an abort, whichever is first. */
    const backoff = () => {
      const ms = BACKOFF_SECONDS[Math.min(failures, BACKOFF_SECONDS.length) - 1] * 1000;
      return new Promise<void>((ok) => {
        let over = false;
        const end = () => {
          if (over) return;
          over = true;
          globalThis.removeEventListener?.('online', end);
          if (wake === end) wake = null;
          ok();
        };
        wake = end;
        globalThis.addEventListener?.('online', end);
        void sleep(ms).then(end);
      });
    };

    /** One request, with the watchdog for a PATCH that stalls while still sending. */
    const call = async (start: (onSent: (n: number) => void) => WireCall, bodySize = 0): Promise<WireResult> => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      let stalled = false;
      let sentAll = bodySize === 0;
      const arm = () => {
        clearTimeout(timer);
        timer = setTimeout(() => {
          stalled = true;
          c.abort();
        }, stallMs);
      };
      const c = start((sent) => {
        if (resuming && sent > 0) setResuming(false);
        sentAll = sent >= bodySize;
        if (sentAll) clearTimeout(timer);
        else arm();
        onProgress(Math.min(offset + sent, size));
      });
      current = c;
      if (!sentAll) arm();
      const r = await c.done;
      clearTimeout(timer);
      current = null;
      return stalled && r.status === -1 ? { status: 0, body: '', offset: null } : r;
    };

    const run = async (): Promise<{ status: number; body: string }> => {
      let needHead = !!req.resume;
      for (;;) {
        if (aborted) return { status: -1, body: '' };
        let r: WireResult;
        if (needHead) {
          r = await call(() => wire.head(target));
          if (aborted) return { status: -1, body: '' };
          if (r.status >= 200 && r.status < 300 && r.offset != null) {
            if (r.offset > size) return fail('The server holds more bytes of this upload than the file has.');
            advance(r.offset);
            needHead = false;
            continue;
          }
          if (r.status >= 200 && r.status < 300) r = { status: 0, body: '', offset: null };
        } else {
          r = await call(
            (onSent) =>
              wire.patch(
                {
                  ...target,
                  onConflict: req.onConflict,
                  offset,
                  length: size,
                  body: req.file.slice(offset),
                },
                onSent,
              ),
            size - offset,
          );
          if (aborted) return { status: -1, body: '' };
          const held = r.offset;
          if (r.status >= 200 && r.status < 300) {
            if (held === size || (held == null && r.status !== 204)) {
              setResuming(false);
              return { status: r.status, body: r.body };
            }
            if (held != null && held > offset && held < size) {
              resyncs = 0;
              advance(held);
              setResuming(false);
              continue;
            }
            // A 2xx that stored nothing, or an offset that makes no sense: treat it as a failure.
            r = { status: 0, body: '', offset: null };
          } else if (r.status === 409 && held != null && held <= size && resyncs < MAX_RESYNCS) {
            resyncs++;
            advance(held);
            continue;
          }
        }
        if (!TRANSIENT.has(r.status)) {
          setResuming(false);
          return { status: r.status, body: r.body };
        }
        failures++;
        if (failures >= maxFailures) {
          setResuming(false);
          return { status: r.status, body: r.body };
        }
        setResuming(true);
        await backoff();
        if (aborted) return { status: -1, body: '' };
        needHead = true;
      }
    };

    const done = run().catch(() => ({ status: 0, body: '' }));
    return {
      done: done.finally(() => setResuming(false)),
      abort: () => {
        if (aborted) return;
        aborted = true;
        current?.abort();
        wake?.();
        // Free the partial at once. Best effort: the server expires it anyway.
        void wire.del(target).catch(() => undefined);
      },
    };
  };
}
