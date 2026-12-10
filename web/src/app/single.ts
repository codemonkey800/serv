// Whether serv is serving one file, read from the shell's `<meta name="serv-single-file">`
// tag. In that mode the UI is the viewer alone: no folder browser, search or write layer.

const META = 'serv-single-file';

let cached: boolean | undefined;

function read(): boolean {
  if (typeof document === 'undefined') return false;
  return document.querySelector(`meta[name="${META}"]`)?.getAttribute('content') === '1';
}

/** True when the server serves a single file. Read from the meta tag once. */
export function single(): boolean {
  return (cached ??= read());
}

/** Tests only: sets or removes the meta tag and drops the cached value. */
export function setSingleForTest(on: boolean): void {
  document.querySelector(`meta[name="${META}"]`)?.remove();
  if (on) {
    const m = document.createElement('meta');
    m.name = META;
    m.content = '1';
    document.head.appendChild(m);
  }
  cached = undefined;
}
