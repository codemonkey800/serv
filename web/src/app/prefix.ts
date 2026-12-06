// The path prefix serv is mounted under (`--path-prefix`), read from the shell's
// `<meta name="serv-path-prefix">` tag. Empty means served at the root.

const META = 'serv-path-prefix';
const VALID = /^(\/[A-Za-z0-9._~-]+)*$/;

let cached: string | undefined;

function read(): string {
  if (typeof document === 'undefined') return '';
  const raw = document.querySelector(`meta[name="${META}"]`)?.getAttribute('content') ?? '';
  return VALID.test(raw) ? raw : '';
}

/** The prefix, e.g. `/files`, or `''`. Read from the meta tag once. */
export function prefix(): string {
  return (cached ??= read());
}

/** Prepends the prefix to a root-relative URL (`/a` becomes `/files/a`). */
export function withPrefix(url: string): string {
  return prefix() + url;
}

/** Drops the prefix: `/files/a` to `/a`, `/files` to `/`; anything outside is unchanged. */
export function stripPrefix(url: string): string {
  const p = prefix();
  if (!p) return url;
  if (url === p) return '/';
  if (url.startsWith(p) && '/?#'.includes(url[p.length])) {
    const rest = url.slice(p.length);
    return rest.startsWith('/') ? rest : '/' + rest;
  }
  return url;
}

/** True for an internal `/__serv/` URL, with or without the prefix. */
export function isServUrl(url: string): boolean {
  return stripPrefix(url).startsWith('/__serv/');
}

/**
 * Tests only: sets the meta tag (`null` removes it) and drops the cached value, so the
 * reader runs again. This is the one way tests choose a prefix.
 */
export function setPrefixForTest(content: string | null): void {
  document.querySelector(`meta[name="${META}"]`)?.remove();
  if (content !== null) {
    const m = document.createElement('meta');
    m.name = META;
    m.content = content;
    document.head.appendChild(m);
  }
  cached = undefined;
}
