import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setPrefixForTest, stripPrefix } from './prefix';
import {
  browseUrl,
  dir,
  entry,
  hash,
  mode,
  navigate,
  parseLocation,
  path,
  rawUrl,
  setNavGuard,
  startRouter,
  syncRoute,
  viewUrl,
} from './router';

describe('parseLocation', () => {
  it('decodes the path and reads view mode, entry and hash', () => {
    const r = parseLocation('/my%20pics/a%23b%3F.jpg', '?view&entry=x%2Fy.txt', '#frag');
    expect(r).toEqual({ path: '/my pics/a#b?.jpg', mode: 'view', entry: 'x/y.txt', hash: '#frag' });
  });

  it('defaults to browse with no entry', () => {
    expect(parseLocation('/', '', '')).toEqual({ path: '/', mode: 'browse', entry: null, hash: '' });
    expect(parseLocation('/a/', '?browse', '').mode).toBe('browse');
  });

  it.each([
    ['//up/pic.gif', '/up/pic.gif'],
    ['/a//b/', '/a/b/'],
    ['/', '/'],
  ])('parses %s as %s', (pathname, expected) => {
    expect(parseLocation(pathname, '', '').path).toBe(expected);
  });

  it('decodes unicode and keeps a malformed escape literal', () => {
    expect(parseLocation('/caf%C3%A9/%E6%97%A5%E6%9C%AC.txt', '', '').path).toBe('/café/日本.txt');
    expect(parseLocation('/100%/x', '', '').path).toBe('/100%/x');
  });
});

describe('url helpers', () => {
  it('rawUrl encodes each segment but keeps slashes', () => {
    expect(rawUrl('/a b/c#d/e?f.txt')).toBe('/a%20b/c%23d/e%3Ff.txt');
    expect(rawUrl('/café/日本.txt')).toBe('/caf%C3%A9/%E6%97%A5%E6%9C%AC.txt');
    expect(rawUrl('rel/x')).toBe('/rel/x');
    expect(rawUrl('/')).toBe('/');
  });

  it('viewUrl appends ?view and an encoded entry', () => {
    expect(viewUrl('/a b/c#.png')).toBe('/a%20b/c%23.png?view');
    expect(viewUrl('/z.zip', 'dir/in side?.txt')).toBe('/z.zip?view&entry=dir%2Fin%20side%3F.txt');
  });

  it('browseUrl ends with a slash', () => {
    expect(browseUrl('/a b')).toBe('/a%20b/');
    expect(browseUrl('/a b/')).toBe('/a%20b/');
    expect(browseUrl('/')).toBe('/');
  });

  it('round-trips through parseLocation', () => {
    const p = '/we ird/#?&%/ünï.txt';
    const u = new URL(viewUrl(p), 'http://x');
    expect(parseLocation(u.pathname, u.search, u.hash).path).toBe(p);
  });
});

describe('navigation', () => {
  let stop: () => void;
  beforeEach(() => {
    history.replaceState(null, '', '/');
    syncRoute();
    flush();
    stop = startRouter();
  });
  afterEach(() => stop());

  it('navigate pushes state and updates the signals', () => {
    const len = history.length;
    navigate('/a%20b/c.txt?view&entry=q#h');
    flush();
    expect(location.pathname).toBe('/a%20b/c.txt');
    expect(history.length).toBe(len + 1);
    expect(path()).toBe('/a b/c.txt');
    expect(mode()).toBe('view');
    expect(entry()).toBe('q');
    expect(hash()).toBe('#h');
    expect(dir()).toBe('/a b/');
  });

  it('navigate with replace does not add history', () => {
    navigate('/x/');
    const len = history.length;
    navigate('/y/', { replace: true });
    flush();
    expect(history.length).toBe(len);
    expect(path()).toBe('/y/');
    expect(mode()).toBe('browse');
    expect(dir()).toBe('/y/');
  });

  it('popstate re-reads location', () => {
    navigate('/one/');
    history.pushState(null, '', '/two/?view');
    window.dispatchEvent(new PopStateEvent('popstate'));
    flush();
    expect(path()).toBe('/two/');
    expect(mode()).toBe('view');
  });

  it('replaces a repeated-slash pathname and preserves the rest of the history entry', () => {
    const state = { index: 1 };
    history.pushState(state, '', `${location.origin}//up//pic.gif?view&entry=a//b#c//d`);
    const len = history.length;
    window.dispatchEvent(new PopStateEvent('popstate'));
    flush();

    expect(location.pathname).toBe('/up/pic.gif');
    expect(location.search).toBe('?view&entry=a//b');
    expect(location.hash).toBe('#c//d');
    expect(history.state).toEqual(state);
    expect(history.length).toBe(len);
    expect(rawUrl(path())).toBe('/up/pic.gif');
  });

  function click(a: HTMLAnchorElement, init: MouseEventInit = {}) {
    document.body.appendChild(a);
    // Registered after the router's listener, so it sees the verdict and stops jsdom navigating.
    let intercepted = false;
    const spy = (e: Event) => {
      intercepted = e.defaultPrevented;
      e.preventDefault();
    };
    document.addEventListener('click', spy);
    a.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, button: 0, ...init }));
    document.removeEventListener('click', spy);
    a.remove();
    flush();
    return { defaultPrevented: intercepted };
  }
  const link = (href: string, attrs: Record<string, string> = {}) => {
    const a = document.createElement('a');
    a.setAttribute('href', href);
    for (const [k, v] of Object.entries(attrs)) a.setAttribute(k, v);
    return a;
  };

  it('intercepts same-origin link clicks', () => {
    const ev = click(link('/docs/guide%20x/'));
    expect(ev.defaultPrevented).toBe(true);
    expect(path()).toBe('/docs/guide x/');
  });

  it('intercepts clicks on elements inside a link', () => {
    const a = link('/inner/');
    const span = document.createElement('span');
    a.appendChild(span);
    document.body.appendChild(a);
    const ev = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 });
    span.dispatchEvent(ev);
    a.remove();
    flush();
    expect(ev.defaultPrevented).toBe(true);
    expect(path()).toBe('/inner/');
  });

  it('leaves modified, non-primary, external, target, download and internal links alone', () => {
    const before = location.href;
    const cases: [HTMLAnchorElement, MouseEventInit][] = [
      [link('/m1/'), { ctrlKey: true }],
      [link('/m2/'), { metaKey: true }],
      [link('/m3/'), { shiftKey: true }],
      [link('/m4/'), { altKey: true }],
      [link('/m5/'), { button: 1 }],
      [link('https://example.com/x'), {}],
      [link('/t/', { target: '_blank' }), {}],
      [link('/d.bin', { download: '' }), {}],
      [link('/__serv/download?path=/', {}), {}],
      [link('/e/', { 'data-external': '' }), {}],
    ];
    for (const [a, init] of cases) {
      const ev = click(a, init);
      expect(ev.defaultPrevented).toBe(false);
    }
    expect(location.href).toBe(before);
  });
});

describe('under a path prefix', () => {
  beforeEach(() => setPrefixForTest('/files'));
  afterEach(() => setPrefixForTest(null));

  it('rawUrl, viewUrl and browseUrl carry the prefix', () => {
    expect(rawUrl('/a b/c')).toBe('/files/a%20b/c');
    expect(rawUrl('/')).toBe('/files/');
    expect(viewUrl('/a b/c.png')).toBe('/files/a%20b/c.png?view');
    expect(viewUrl('/z.zip', 'in side.txt')).toBe('/files/z.zip?view&entry=in%20side.txt');
    expect(browseUrl('/a b')).toBe('/files/a%20b/');
    expect(browseUrl('/')).toBe('/files/');
  });

  it('parses the location with the prefix stripped into a root-relative path', () => {
    const u = new URL(viewUrl('/we ird/ünï.txt'), 'http://x');
    expect(parseLocation(stripPrefix(u.pathname), u.search, u.hash).path).toBe('/we ird/ünï.txt');
    expect(parseLocation(stripPrefix('/files'), '', '').path).toBe('/');
    expect(parseLocation(stripPrefix('/files/'), '', '').path).toBe('/');
  });

  describe('navigation', () => {
    let stop: () => void;
    beforeEach(() => {
      history.replaceState(null, '', '/files/');
      syncRoute();
      flush();
      stop = startRouter();
    });
    afterEach(() => {
      stop();
      history.replaceState(null, '', '/');
    });

    function click(href: string) {
      const a = document.createElement('a');
      a.setAttribute('href', href);
      document.body.appendChild(a);
      let intercepted = false;
      const spy = (e: Event) => {
        intercepted = e.defaultPrevented;
        e.preventDefault();
      };
      document.addEventListener('click', spy);
      a.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 }));
      document.removeEventListener('click', spy);
      a.remove();
      flush();
      return intercepted;
    }

    it('reads the route from the prefixed location', () => {
      history.replaceState(null, '', '/files/a%20b/c.txt?view');
      syncRoute();
      flush();
      expect(path()).toBe('/a b/c.txt');
      expect(mode()).toBe('view');
      expect(dir()).toBe('/a b/');
    });

    it('intercepts links inside the prefix only', () => {
      expect(click('/files/a/')).toBe(true);
      expect(path()).toBe('/a/');
      expect(click('/files/__serv/download?path=/x')).toBe(false);
      expect(click('/__serv/download?path=/x')).toBe(false);
      expect(click('/other/')).toBe(false);
      expect(path()).toBe('/a/');
    });
  });
});

describe('navigation guard', () => {
  beforeEach(() => {
    history.replaceState(null, '', '/a/');
    syncRoute();
    flush();
  });
  afterEach(() => setNavGuard(null));

  it('blocks navigate while the guard says no, and lets it through once removed', () => {
    const guard = vi.fn(() => false);
    setNavGuard(guard);
    expect(navigate('/b/')).toBe(false);
    expect(guard).toHaveBeenCalledTimes(1);
    expect(path()).toBe('/a/');
    expect(location.pathname).toBe('/a/');
    setNavGuard(null);
    expect(navigate('/b/')).toBe(true);
    flush();
    expect(path()).toBe('/b/');
  });

  it('lets navigate through when the guard says yes', () => {
    setNavGuard(() => true);
    navigate('/c/');
    flush();
    expect(path()).toBe('/c/');
  });
});
