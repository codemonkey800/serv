// Save to Photos: loads photos and videos into memory and hands them to the system share sheet,
// whose Save Image and Save Video rows put them in the gallery. On an iPhone a download only
// reaches Files.
import { isAbort } from '../api/error';
import type { Entry } from '../api/types';
import { isTouch } from '../lib/touch';
import { extOf } from '../viewer/kind';

/**
 * The most bytes one save holds in memory, whether it is one file or many. It is conservative:
 * WebKit copies the shared files again after the tap, so a save can take about three times this
 * much at its peak, and the limit hasn't been tried on an iPhone.
 */
export const MAX_SAVE_BYTES = 200 * 1024 * 1024;
export const MAX_SAVE_FILES = 50;

// By extension, not by the server's MIME type: --mimetypes can override that, and the share
// sheet needs the real one.
const TYPES = new Map([
  ['jpg', 'image/jpeg'],
  ['jpeg', 'image/jpeg'],
  ['png', 'image/png'],
  ['gif', 'image/gif'],
  ['webp', 'image/webp'],
  ['heic', 'image/heic'],
  ['heif', 'image/heif'],
  ['mp4', 'video/mp4'],
  ['mov', 'video/quicktime'],
]);

/** The MIME type a file is shared as, or null when its type can't be saved to Photos. */
export function saveType(name: string): string | null {
  return TYPES.get(extOf(name)) ?? null;
}

/**
 * True on an iPhone or iPad whose browser can share files, which needs a secure context. On a
 * desktop the share sheet leads to no gallery.
 *
 * Chromium, the only engine with `userAgentData`, is left out: its `share()` refuses more than 10
 * files, more than 50 MB, and `.mov`, `.heic` and `.heif`, none of which `canShare()` checks, so a
 * save would load everything and then fail. Android's share sheet has no gallery row either.
 */
export function saveSupported(): boolean {
  try {
    return (
      globalThis.isSecureContext === true &&
      typeof navigator.share === 'function' &&
      typeof navigator.canShare === 'function' &&
      !('userAgentData' in navigator) &&
      isTouch()
    );
  } catch {
    return false;
  }
}

/** What `canShare` answered for each extension. */
const probes = new Map<string, boolean>();

/** True when the file of this name can be offered to the share sheet. */
export function canSave(name: string): boolean {
  const type = saveType(name);
  if (type === null || !saveSupported()) return false;
  const ext = extOf(name);
  let ok = probes.get(ext);
  if (ok === undefined) {
    try {
      ok = navigator.canShare({ files: [new File([''], 'probe.' + ext, { type })] });
    } catch {
      ok = false;
    }
    probes.set(ext, ok);
  }
  return ok;
}

/** Test hook: forgets what `canShare` answered. */
export function resetSaveSupport(): void {
  probes.clear();
}

export interface SaveItem {
  name: string;
  url: string;
  /** In bytes, 0 when unknown. */
  size: number;
  /** In epoch milliseconds. */
  mtime?: number;
}

/** The entries of a selection that can be saved, in order, and how many were left out. */
export function pickSavable(entries: Entry[]): { entries: Entry[]; skipped: number } {
  const picked = entries.filter((e) => !e.isDir && canSave(e.name));
  return { entries: picked, skipped: entries.length - picked.length };
}

/** True when the files are too many, or too large by their listed sizes, to save at once. */
export function overLimit(items: SaveItem[]): boolean {
  return items.length > MAX_SAVE_FILES || items.reduce((sum, i) => sum + i.size, 0) > MAX_SAVE_BYTES;
}

export type SaveErrorReason = 'http' | 'network' | 'too-large' | 'not-media';

/** Why a file couldn't be loaded. A cancelled load rejects with an AbortError instead. */
export class SaveError extends Error {
  readonly reason: SaveErrorReason;
  /** HTTP status, or 0 when there was no response. */
  readonly status: number;

  constructor(reason: SaveErrorReason, status = 0) {
    super(`couldn't load the file: ${reason}`);
    this.name = 'SaveError';
    this.reason = reason;
    this.status = status;
  }
}

export interface LoadOptions {
  signal: AbortSignal;
  /** The request is dropped once the file is known to be larger than this. */
  maxBytes: number;
  /** `total` is 0 when the size is unknown. */
  onProgress(loaded: number, total: number): void;
}

/**
 * Loads one file as a `File` ready to share. This is XHR rather than `fetch` because it reports
 * progress while the browser keeps the bytes in one blob.
 */
export function loadFile(item: SaveItem, { signal, maxBytes, onProgress }: LoadOptions): Promise<File> {
  return new Promise((resolve, reject) => {
    const aborted = () => new DOMException('Aborted', 'AbortError');
    if (signal.aborted) return reject(aborted());
    const xhr = new XMLHttpRequest();
    // One signal serves a whole selection, so each request takes its listener with it.
    const settle = () => {
      xhr.onprogress = null;
      signal.removeEventListener('abort', cancel);
    };
    const fail = (e: Error) => {
      settle();
      reject(e);
    };
    // Settle before `abort()`, which fires its events synchronously.
    const stop = (e: Error) => {
      fail(e);
      xhr.abort();
    };
    const cancel = () => stop(aborted());

    xhr.onprogress = (e) => {
      const total = e.lengthComputable ? e.total : item.size;
      if (total > maxBytes || e.loaded > maxBytes) return stop(new SaveError('too-large', xhr.status));
      onProgress(e.loaded, total);
    };
    xhr.onload = () => {
      const { status } = xhr;
      if (status !== 200) return fail(new SaveError('http', status));
      const blob = xhr.response as Blob | null;
      // The browser gives up on a body it can't hold by answering null.
      if (!blob) return fail(new SaveError('network', status));
      // A proxy's sign-in page, not the file.
      if (blob.type.startsWith('text/html')) return fail(new SaveError('not-media', status));
      if (blob.size > maxBytes) return fail(new SaveError('too-large', status));
      settle();
      const type = saveType(item.name) ?? blob.type;
      resolve(new File([blob], item.name, { type, lastModified: item.mtime || Date.now() }));
    };
    xhr.onerror = () => fail(new SaveError('network'));

    xhr.open('GET', item.url);
    xhr.responseType = 'blob';
    xhr.send();
    signal.addEventListener('abort', cancel);
  });
}

export type ShareOutcome = 'shared' | 'dismissed' | 'blocked' | 'failed';

/**
 * Opens the share sheet with the files. `navigator.share` is called before this returns, so that
 * a click handler's user activation still covers it. `shared` means a target took the files; the
 * page can't tell which one.
 */
export function shareFiles(files: File[]): Promise<ShareOutcome> {
  try {
    if (!navigator.canShare({ files })) return Promise.resolve('failed');
    // Only the files: a title or text would be shared along with them.
    return navigator.share({ files }).then(
      (): ShareOutcome => 'shared',
      (e: unknown): ShareOutcome => {
        if (isAbort(e)) return 'dismissed';
        return e instanceof DOMException && e.name === 'NotAllowedError' ? 'blocked' : 'failed';
      },
    );
  } catch {
    return Promise.resolve('failed');
  }
}
