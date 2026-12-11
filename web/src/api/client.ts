import { withPrefix } from '../app/prefix';
import { ApiError, errorFromResponse, isAbort } from './error';
import type {
  ArchiveFormat,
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

export const remove = (path: string, recursive = false, signal?: AbortSignal) =>
  writeJson<{ ok: true }>(servUrl('/api/fs/delete'), { path, recursive }, signal);
