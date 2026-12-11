import { encodePath } from './client';
import { entry, hash, mode, path } from '../app/router';

/** The sign-in link for `info.signIn`, coming back to `next` (root-relative, no path prefix). */
export function signInHref(signIn: string, next: string): string {
  return signIn + '&next=' + encodeURIComponent(next);
}

/**
 * Where the router is, as a root-relative path with its search and hash and no path prefix:
 * what the server wants in `next`. Built from the router's state, which already dropped the prefix.
 */
export function currentNext(): string {
  const e = entry();
  const search = mode() === 'view' ? '?view' + (e != null ? '&entry=' + encodeURIComponent(e) : '') : '';
  return encodePath(path()) + search + hash();
}
