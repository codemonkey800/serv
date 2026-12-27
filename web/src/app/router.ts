import { createSignal } from 'solid-js';
import { encodePath } from '../api/client';
import { isServUrl, prefix, stripPrefix, withPrefix } from './prefix';

export type Mode = 'browse' | 'view';

export interface Route {
  path: string;
  mode: Mode;
  entry: string | null;
  hash: string;
}

function decodeSegment(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s; // malformed escape: keep it literal
  }
}

function collapseSlashes(pathname: string): string {
  return pathname.replace(/\/{2,}/g, '/');
}

/** Parses a pathname, search string and hash into the route signals' values. */
export function parseLocation(pathname: string, search: string, hash: string): Route {
  const path = collapseSlashes(pathname).split('/').map(decodeSegment).join('/') || '/';
  const params = new URLSearchParams(search);
  return {
    path,
    // `?view` marks a file in the viewer; everything else is the browser.
    mode: params.has('view') ? 'view' : 'browse',
    entry: params.get('entry'),
    hash,
  };
}

function read(): Route {
  const { pathname, search, hash } = location;
  const collapsed = collapseSlashes(pathname);
  if (collapsed !== pathname) {
    history.replaceState(history.state, '', collapsed + search + hash);
  }
  return parseLocation(stripPrefix(collapsed), search, hash);
}

const initial = read();
const [path, setPath] = createSignal(initial.path);
const [mode, setMode] = createSignal<Mode>(initial.mode);
const [entry, setEntry] = createSignal<string | null>(initial.entry);
const [hash, setHash] = createSignal(initial.hash);

export { path, mode, entry, hash };

/** Re-reads `location` into the signals. */
export function syncRoute() {
  const r = read();
  setPath(r.path);
  setMode(r.mode);
  setEntry(r.entry);
  setHash(r.hash);
}

/** The folder being browsed, or the folder holding the viewed file. */
export function dir(): string {
  const p = path();
  return p.endsWith('/') ? p : p.slice(0, p.lastIndexOf('/') + 1) || '/';
}

let navGuard: (() => boolean) | null = null;

/**
 * Installs a check that every in-app `navigate` runs first: when it returns false, the move does
 * not happen. The viewer sets it while an editor holds unsaved changes. `null` removes it.
 */
export function setNavGuard(fn: (() => boolean) | null) {
  navGuard = fn;
}

/** Goes to `url`. False when the nav guard refused the move. */
export function navigate(url: string, opts: { replace?: boolean } = {}): boolean {
  if (navGuard && !navGuard()) return false;
  const target = new URL(url, location.href);
  if (target.origin !== location.origin) {
    location.assign(target.href);
    return true;
  }
  const rel = target.pathname + target.search + target.hash;
  if (opts.replace) history.replaceState(null, '', rel);
  else history.pushState(null, '', rel);
  syncRoute();
  return true;
}

// ---- URL helpers ----

/**
 * URL of a root-relative path, under the path prefix. Each segment is encoded, so `#`, `?`,
 * spaces and unicode are safe.
 */
export function rawUrl(p: string): string {
  return withPrefix(encodePath(p));
}

/** Viewer URL for a file, or for an entry inside an archive. */
export function viewUrl(p: string, zipEntry?: string): string {
  return rawUrl(p) + '?view' + (zipEntry != null ? '&entry=' + encodeURIComponent(zipEntry) : '');
}

/** Browser URL for a folder. */
export function browseUrl(d: string): string {
  const u = rawUrl(d);
  return u.endsWith('/') ? u : u + '/';
}

// ---- global wiring ----

/** True when a click on `a` should be handled by the router. */
function shouldIntercept(e: MouseEvent, a: HTMLAnchorElement): boolean {
  if (e.defaultPrevented || e.button !== 0) return false;
  if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return false;
  if (a.target && a.target !== '_self') return false;
  if (a.hasAttribute('download') || a.hasAttribute('data-external')) return false;
  const u = new URL(a.href, location.href);
  if (u.origin !== location.origin) return false;
  // Internal routes (assets, thumbs, downloads, ...) are real requests. So is the sign-in
  // route, `/__serv?login`, whose pathname has no trailing slash.
  if (isServUrl(u.pathname) || stripPrefix(u.pathname) === '/__serv') return false;
  // Outside the prefix the path isn't ours: another app on the same origin, so let the browser go.
  return !prefix() || stripPrefix(u.pathname) !== u.pathname;
}

function onClick(e: MouseEvent) {
  const a = (e.target as Element | null)?.closest?.('a');
  if (!a || !a.hasAttribute('href') || !shouldIntercept(e, a)) return;
  e.preventDefault();
  navigate(a.href);
}

/** Starts listening for popstate and link clicks. Returns a function that stops. */
export function startRouter(): () => void {
  syncRoute();
  window.addEventListener('popstate', syncRoute);
  document.addEventListener('click', onClick);
  return () => {
    window.removeEventListener('popstate', syncRoute);
    document.removeEventListener('click', onClick);
  };
}
