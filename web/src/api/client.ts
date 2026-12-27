import { withPrefix } from '../app/prefix';
import { ApiError, errorFromResponse, isAbort } from './error';
import type {
  ArchiveFormat,
  CopyResult,
  Entry,
  Info,
  Listing,
  MetaResponse,
  OnConflict,
  SearchResponse,
  SizeResponse,
  SubtitlesResponse,
  ZipListing,
} from './types';

/** Encodes each path segment, keeping `/`. Used for raw URLs and `?path=` values. */
export function encodePath(path: string): string {
  const p = path.startsWith('/') ? path : '/' + path;
  return p.split('/').map(encodeURIComponent).join('/');
}

/** An internal route under the path prefix: `servUrl('/api/info')` is `/__serv/api/info`. */
export function servUrl(route: string): string {
  return withPrefix('/__serv' + route);
}

function query(params: Record<string, string | number | boolean | undefined>): string {
  const parts: string[] = [];
  for (const [k, v] of Object.entries(params)) {
    if (v === undefined || v === false || v === '') continue;
    // Booleans are `1` for true; absent means false (docs/api.md).
    parts.push(`${k}=${v === true ? '1' : k === 'path' ? encodePath(String(v)) : encodeURIComponent(String(v))}`);
  }
  return parts.length ? '?' + parts.join('&') : '';
}

// `prefix` is a zip-internal name, not a path; it must not get a leading `/`.
function zipQuery(path: string, prefix?: string): string {
  const parts = [`path=${encodePath(path)}`];
  if (prefix) parts.push(`prefix=${encodeURIComponent(prefix)}`);
  return '?' + parts.join('&');
}

/**
 * Marks a request as coming from the UI. The server then answers a refusal with a plain 401, so
 * the browser doesn't open its own login dialog. Add it to every `fetch` the UI makes.
 */
export const UI_HEADERS = { 'X-Serv-UI': '1' } as const;

async function send(url: string, init: RequestInit): Promise<Response> {
  let res: Response;
  try {
    res = await fetch(url, { ...init, headers: { ...UI_HEADERS, ...(init.headers as Record<string, string> | undefined) } });
  } catch (e) {
    if (isAbort(e)) throw e;
    throw new ApiError('network', e instanceof Error ? e.message : 'network error', 0);
  }
  if (!res.ok) throw await errorFromResponse(res);
  return res;
}

async function getJson<T>(url: string, signal?: AbortSignal): Promise<T> {
  const res = await send(url, { signal, headers: { Accept: 'application/json' } });
  try {
    return (await res.json()) as T;
  } catch {
    throw new ApiError('unknown', 'invalid JSON response', res.status);
  }
}

const WRITE = { 'X-Serv-Write': '1' };

async function writeJson<T>(url: string, body: unknown, signal?: AbortSignal): Promise<T> {
  const res = await send(url, {
    method: 'POST',
    signal,
    headers: { ...WRITE, 'Content-Type': 'application/json', Accept: 'application/json' },
    body: JSON.stringify(body),
  });
  return (await res.json()) as T;
}

// ---- read routes ----

export const fetchInfo = (signal?: AbortSignal) => getJson<Info>(servUrl('/api/info'), signal);

export const fetchList = (path: string, opts: { hidden?: boolean } = {}, signal?: AbortSignal) =>
  getJson<Listing>(servUrl('/api/list') + query({ path, hidden: opts.hidden }), signal);

export const search = (
  q: string,
  opts: { path?: string; limit?: number; hidden?: boolean } = {},
  signal?: AbortSignal,
) => getJson<SearchResponse>(servUrl('/api/search') + query({ q, ...opts }), signal);

export const folderSize = (path: string, signal?: AbortSignal) =>
  getJson<SizeResponse>(servUrl('/api/size') + query({ path }), signal);

export const meta = (path: string, signal?: AbortSignal) =>
  getJson<MetaResponse>(servUrl('/api/meta') + query({ path }), signal);

export const subtitles = (path: string, signal?: AbortSignal) =>
  getJson<SubtitlesResponse>(servUrl('/api/subtitles') + query({ path }), signal);

export const zipList = (path: string, prefix?: string, signal?: AbortSignal) =>
  getJson<ZipListing>(servUrl('/api/zip/list') + zipQuery(path, prefix), signal);

// ---- byte routes: URLs for <img>, <video>, <a href>, and a text fetch ----

export const zipEntryUrl = (path: string, entry: string) =>
  servUrl(`/zip/entry?path=${encodePath(path)}&entry=${encodeURIComponent(entry)}`);
export const thumbUrl = (path: string, size: 128 | 256 | 512) =>
  servUrl('/thumb') + query({ path, size });
export const vttUrl = (path: string) => servUrl('/vtt') + query({ path });
/** A folder as an archive. `zip` is the default, so its URL carries no `format`. */
export const downloadUrl = (path: string, format: ArchiveFormat = 'zip') =>
  servUrl('/download') + query({ path, format: format === 'zip' ? undefined : format });
export const livereloadUrl = () => servUrl('/livereload');

/** How to ask for the named entries of a folder as one archive: a URL, or a form to post. */
export type DownloadRequest =
  | { method: 'GET'; url: string }
  | { method: 'POST'; action: string; fields: [string, string][] };

/** The longest download URL to use. Past it the parameters go in a form body. */
const MAX_DOWNLOAD_URL = 2000;

/**
 * `names` are entries of the folder `dir`, as listed. A form's `fields` hold plain values. Null when
 * there is no way to ask: too long for a URL, with a line break that a form would not keep.
 */
export function selectionDownload(
  dir: string,
  names: readonly string[],
  format: ArchiveFormat = 'zip',
): DownloadRequest | null {
  const url = downloadUrl(dir, format) + names.map((n) => `&name=${encodeURIComponent(n)}`).join('');
  if (url.length <= MAX_DOWNLOAD_URL) return { method: 'GET', url };
  // A form turns a line break in a value into CRLF, which would name another entry.
  if ([dir, ...names].some((s) => /[\r\n]/.test(s))) return null;
  const fields: [string, string][] = [['path', dir]];
  if (format !== 'zip') fields.push(['format', format]);
  for (const n of names) fields.push(['name', n]);
  return { method: 'POST', action: servUrl('/download'), fields };
}

/** Fetches a text body such as a zip entry or raw file. */
export async function fetchText(url: string, signal?: AbortSignal): Promise<string> {
  return (await send(url, { signal })).text();
}

/**
 * Fetches a file's SHA-256 as 64 lowercase hex characters (`GET <path>?hash`).
 * Anything else, such as an HTML page from a dev server or proxy, is rejected.
 */
export async function fileHash(path: string, signal?: AbortSignal): Promise<string> {
  const res = await send(withPrefix(encodePath(path)) + '?hash', { signal });
  const reject = () => {
    void res.body?.cancel().catch(() => {});
    return new ApiError('unknown', 'invalid hash response', 200);
  };
  // A proxy that ignores the query string would answer with the whole file; don't buffer it.
  const length = res.headers.get('Content-Length');
  if (length !== null && Number(length) > 65) throw reject();
  const type = res.headers.get('Content-Type');
  if (type !== null && !/^text\/plain\b/i.test(type)) throw reject();
  const digest = (await res.text()).trim();
  if (!/^[0-9a-f]{64}$/.test(digest)) throw new ApiError('unknown', 'invalid hash response', 200);
  return digest;
}

// ---- write routes (need --write; send X-Serv-Write: 1) ----

export async function upload(
  dir: string,
  name: string,
  body: Blob,
  opts: { onConflict?: OnConflict } = {},
  signal?: AbortSignal,
): Promise<Entry> {
  const res = await send(
    servUrl('/api/fs/upload') + query({ path: dir, name, onConflict: opts.onConflict === 'fail' ? undefined : opts.onConflict }),
    { method: 'PUT', signal, headers: { ...WRITE, Accept: 'application/json' }, body },
  );
  return (await res.json()) as Entry;
}

export const mkdir = (path: string, name: string, signal?: AbortSignal) =>
  writeJson<Entry>(servUrl('/api/fs/mkdir'), { path, name }, signal);

export const rename = (path: string, newName: string, signal?: AbortSignal) =>
  writeJson<Entry>(servUrl('/api/fs/rename'), { path, newName }, signal);

/** Moves `path` into the folder `dest`, keeping its name. */
export const move = (path: string, dest: string, signal?: AbortSignal) =>
  writeJson<Entry>(servUrl('/api/fs/move'), { path, dest }, signal);

/**
 * Copies `path` into the folder `dest`, never replacing anything. `onConflict: 'rename'` numbers a
 * taken name. A partial copy (207) resolves too: check `failed` and `stopped`.
 */
export const copy = (
  path: string,
  dest: string,
  opts: { newName?: string; onConflict?: 'fail' | 'rename' } = {},
  signal?: AbortSignal,
) =>
  writeJson<CopyResult>(
    servUrl('/api/fs/copy'),
    { path, dest, newName: opts.newName, onConflict: opts.onConflict === 'rename' ? 'rename' : undefined },
    signal,
  );

/**
 * Deletes `path`. With `trash`, the caller was told it goes to the trash: a server that no longer
 * keeps one answers 409 and deletes nothing.
 */
export const remove = (path: string, recursive = false, trash = false, signal?: AbortSignal) =>
  writeJson<{ ok: true }>(servUrl('/api/fs/delete'), { path, recursive, trash: trash || undefined }, signal);

/** Concatenates stream chunks into one array. */
function concat(chunks: Uint8Array[], total: number): Uint8Array {
  const out = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) {
    out.set(c, at);
    at += c.length;
  }
  return out;
}

/**
 * Fetches a raw file for the editor: always from the network (`cache: 'reload'`, which also
 * refreshes the browser's cache entry), with its `ETag`. Stops reading past `max` bytes and
 * answers `tooBig` with no bytes.
 */
export async function readForEdit(
  path: string,
  max: number,
  signal?: AbortSignal,
): Promise<{ bytes: Uint8Array; etag: string | null; tooBig: boolean }> {
  const res = await send(withPrefix(encodePath(path)), { signal, cache: 'reload' });
  const etag = res.headers.get('ETag');
  const tooBig = () => {
    void res.body?.cancel().catch(() => {});
    return { bytes: new Uint8Array(0), etag, tooBig: true };
  };
  const length = res.headers.get('Content-Length');
  if (length !== null && Number(length) > max) return tooBig();
  if (!res.body) {
    const bytes = new Uint8Array(await res.arrayBuffer());
    return bytes.length > max ? { bytes: new Uint8Array(0), etag, tooBig: true } : { bytes, etag, tooBig: false };
  }
  const reader = res.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.length;
    if (total > max) {
      void reader.cancel().catch(() => {});
      return { bytes: new Uint8Array(0), etag, tooBig: true };
    }
    chunks.push(value);
  }
  return { bytes: concat(chunks, total), etag, tooBig: false };
}

/**
 * Creates or replaces a text file (`PUT /__serv/api/fs/edit`). `ifMatch` goes out as `If-Match`:
 * a changed file is a 412 `ApiError`. A taken name with the default `onConflict: 'fail'` is a 409.
 */
export async function editFile(
  dir: string,
  name: string,
  text: string | Blob,
  opts: { onConflict?: 'fail' | 'overwrite'; ifMatch?: string } = {},
  signal?: AbortSignal,
): Promise<{ entry: Entry; etag: string | null }> {
  const headers: Record<string, string> = {
    ...WRITE,
    'Content-Type': 'text/plain;charset=utf-8',
    Accept: 'application/json',
  };
  if (opts.ifMatch) headers['If-Match'] = opts.ifMatch;
  const res = await send(
    servUrl('/api/fs/edit') + query({ path: dir, name, onConflict: opts.onConflict === 'overwrite' ? 'overwrite' : 'fail' }),
    { method: 'PUT', signal, headers, body: text },
  );
  return { entry: (await res.json()) as Entry, etag: res.headers.get('ETag') };
}
