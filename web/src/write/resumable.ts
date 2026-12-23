// The resumable upload sender. It speaks the PATCH scheme of docs/api.md (`Upload-Offset`,
// `Upload-Length`, `Upload-Token`) on the API door: the file goes up in pieces of `PIECE_SIZE`,
// one PATCH each, one after the other, each starting at the offset the server answered. When the
// connection drops, a laptop sleeps or a proxy answers 499/502/503/504 it waits, asks the server
// how many bytes it holds (HEAD) and continues from there. A 409 carries the server's real offset,
// so two tabs or a zombie request just re-sync.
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
  /**
   * Called at most once, when a start with `resume` first learns from the server how many bytes it
   * already holds, before any byte of this start is sent.
   */
  onResumed?: (held: number) => void,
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
  token: string;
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
  /** Bytes of the file sent per `PATCH`. Default 8 MiB. */
  pieceSize?: number;
  /**
   * Abort a PATCH that has started sending and then reports nothing for this long while bytes of its
   * piece remain. Default 30 s.
   */
  stallMs?: number;
  /** Abort a HEAD that gets no answer for this long. Default 30 s. */
  headMs?: number;
  /**
   * Abort a PATCH that reports no bytes sent for this long from its start (it may still be queued in
   * the browser), or whose piece is all sent and that gets no answer for this long. Default 5 min.
   */
  responseMs?: number;
  /** Failures with the upload getting no further than before, before the error goes to the queue. Default 10. */
  maxFailures?: number;
}

/** Seconds to wait after the 1st, 2nd, ... failure in a row; the last value repeats. */
export const BACKOFF_SECONDS = [1, 2, 4, 8, 15, 30];
/** Bytes of a file sent per PATCH, so no single request carries a whole large file past a proxy's per-request limit. */
export const PIECE_SIZE = 8 * 1024 * 1024;
export const STALL_MS = 30_000;
/** How long a HEAD may go unanswered. */
export const HEAD_MS = 30_000;
/**
 * How long the server may take to answer a PATCH whose piece is all sent. The one that completes
 * the file fsyncs it first; earlier pieces are answered once their bytes are stored, and share the limit.
 * A PATCH that has not reported any bytes sent yet gets as long: the browser may be holding it back
 * until a connection is free.
 */
export const RESPONSE_MS = 300_000;
export const MAX_FAILURES = 10;
/**
 * 409s whose offset is no further than the upload has already been, followed before the sender gives
 * up. Getting further starts the count again.
 */
export const MAX_RESYNCS = 5;

// 499: Traefik may answer it when its read timeout cuts a request body off.
const TRANSIENT: ReadonlySet<number> = new Set([0, 408, 429, 499, 502, 503, 504]);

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

/** Generates 128 random bits as hex, including on plain HTTP. */
export function newUploadToken(): string {
  const bytes = globalThis.crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
}

/** Server-accepted tokens for anonymous uploads. */
export const UPLOAD_TOKEN_PATTERN = /^[A-Za-z0-9._-]{16,64}$/;

/** The default wire: XMLHttpRequest, because fetch can't report upload progress. */
export const xhrWire: Wire = {
  patch(a, onProgress) {
    const conflict = a.onConflict === 'fail' ? '' : `&onConflict=${a.onConflict}`;
    return xhrCall(
      'PATCH',
      route(a) + conflict,
      { 'Upload-Offset': String(a.offset), 'Upload-Length': String(a.length), 'Upload-Token': a.token },
      a.body,
      onProgress,
    );
  },
  head(a) {
    return xhrCall('HEAD', route(a), { 'Upload-Token': a.token }, undefined);
  },
  async del(a) {
    await xhrCall('DELETE', route(a), { 'Upload-Token': a.token }, undefined).done;
  },
};

const realSleep = (ms: number) => new Promise<void>((ok) => setTimeout(ok, ms));

const fail = (message: string): WireResult => ({ status: 400, body: JSON.stringify({ message }), offset: null });

/** Builds a sender that retries and resumes. Use it as the queue's `send`. */
export function resumableSender(opts: ResumableOptions = {}): ResumableSender {
  const wire = opts.wire ?? xhrWire;
  const sleep = opts.sleep ?? realSleep;
  const pieceSize = Math.max(1, Math.floor(opts.pieceSize ?? PIECE_SIZE));
  const stallMs = opts.stallMs ?? STALL_MS;
  const headMs = opts.headMs ?? HEAD_MS;
  const responseMs = opts.responseMs ?? RESPONSE_MS;
  const maxFailures = opts.maxFailures ?? MAX_FAILURES;

  return (req, onProgress, onState, onResumed) => {
    const size = req.file.size;
    const token = req.token && UPLOAD_TOKEN_PATTERN.test(req.token) ? req.token : newUploadToken();
    const target: WireTarget = { dir: req.dir, name: req.name, token };
    let aborted = false;
    let resuming = false;
    let offset = 0;
    /** The furthest offset the server has answered. */
    let highest = 0;
    let failures = 0;
    let resyncs = 0;
    let current: WireCall | null = null;
    let wake: (() => void) | null = null;

    const setResuming = (v: boolean) => {
      if (resuming === v) return;
      resuming = v;
      onState?.(v);
    };

    /**
     * Moves to the server's offset. Only an offset past every earlier one is progress and clears the
     * failure and re-sync counts: sending again what the server had and lost is not.
     */
    const advance = (to: number) => {
      if (to > highest) {
        highest = to;
        failures = 0;
        resyncs = 0;
      }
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

    /**
     * One request (so one per piece), with its watchdogs: a PATCH that stalls after it has started
     * sending, and any request that gets no answer (a HEAD, or a PATCH whose body is all sent) within
     * `waitMs`, which is what a half-open connection after a sleep looks like. Until the first upload
     * progress event a PATCH gets `waitMs` too: it may be waiting in the browser's queue for a free
     * connection. An `online` event aborts it: the connection it used is gone. All three come back as
     * a network error (status 0).
     * Progress counts from the offset the request started at, never past the end of its body.
     */
    const call = async (
      start: (onSent: (n: number) => void) => WireCall,
      bodySize = 0,
      waitMs = headMs,
    ): Promise<WireResult> => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      let lost = false;
      let settled = false;
      const base = offset;
      const arm = (ms: number) => {
        clearTimeout(timer);
        timer = setTimeout(() => {
          lost = true;
          c.abort();
        }, ms);
      };
      const onOnline = () => {
        lost = true;
        c.abort();
      };
      const c = start((sent) => {
        // A late report belongs to an offset that has moved on.
        if (settled) return;
        const n = Math.min(sent, bodySize);
        if (resuming && n > 0) setResuming(false);
        arm(n >= bodySize ? waitMs : stallMs);
        onProgress(Math.min(base + n, size));
      });
      current = c;
      // Unless the request reported progress while starting, which armed it already.
      if (timer === undefined) arm(waitMs);
      globalThis.addEventListener?.('online', onOnline);
      const r = await c.done;
      settled = true;
      globalThis.removeEventListener?.('online', onOnline);
      clearTimeout(timer);
      current = null;
      return lost && r.status === -1 ? { status: 0, body: '', offset: null } : r;
    };

    const run = async (): Promise<{ status: number; body: string }> => {
      let needHead = !!req.resume;
      let askingHeld = needHead;
      if (needHead) setResuming(true);
      for (;;) {
        if (aborted) return { status: -1, body: '' };
        let r: WireResult;
        if (needHead) {
          r = await call(() => wire.head(target));
          if (aborted) return { status: -1, body: '' };
          if (r.status >= 200 && r.status < 300 && r.offset != null) {
            if (r.offset > size) return fail('The server holds more bytes of this upload than the file has.');
            advance(r.offset);
            if (askingHeld) {
              askingHeld = false;
              onResumed?.(Math.min(r.offset, size));
            }
            needHead = false;
            continue;
          }
          if (r.status >= 200 && r.status < 300) r = { status: 0, body: '', offset: null };
        } else {
          // Cut from the server's offset. Empty for a zero-byte file and for the PATCH that only
          // completes an upload the server already holds in full.
          const end = Math.min(offset + pieceSize, size);
          r = await call(
            (onSent) =>
              wire.patch(
                {
                  ...target,
                  onConflict: req.onConflict,
                  offset,
                  length: size,
                  body: req.file.slice(offset, end),
                },
                onSent,
              ),
            end - offset,
            responseMs,
          );
          if (aborted) return { status: -1, body: '' };
          const held = r.offset;
          if (r.status >= 200 && r.status < 300) {
            // An answer with no offset means "finished" only for the piece that reaches the end.
            if (held === size || (held == null && r.status !== 204 && end === size)) {
              setResuming(false);
              return { status: r.status, body: r.body };
            }
            if (held != null && held > offset && held < size) {
              advance(held);
              setResuming(false);
              continue;
            }
            // A 2xx that stored nothing, or an offset that makes no sense: treat it as a failure.
            r = { status: 0, body: '', offset: null };
          } else if (r.status === 409 && held != null) {
            // An answer with an offset is about the offset, not about the name: follow it, and
            // when it won't settle fail with a message of its own, never as a name conflict.
            if (held > size) return fail('The server holds more bytes of this upload than the file has.');
            if (resyncs >= MAX_RESYNCS) {
              setResuming(false);
              return fail('The upload kept going out of step with the server. Retry it.');
            }
            const progressed = held > highest;
            advance(held);
            if (!progressed) resyncs++;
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
