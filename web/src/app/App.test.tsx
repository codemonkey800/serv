import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { listings } from '../api/cache';
import { currentInfo, resetInfo } from '../api/info';
import { resetSearch } from '../search';
import { App, stray } from './App';
import { crumbs } from './crumbs';
import { syncRoute } from './router';
import { setSingleForTest } from './single';

const info = {
  version: '1',
  rootName: 'r',
  writable: false,
  auth: false,
  tls: false,
  liveReload: false,
  thumbs: true,
  readme: true,
  ffmpeg: false,
  lanUrls: [],
  maxUpload: null,
  maxEdit: 1048576,
  trashExpiry: null,
  uploadExpiry: 86400,
  file: null,
};

function stub(writable: boolean) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async () => new Response(JSON.stringify({ ...info, writable, can: writable ? ['read', 'upload', 'mkdir', 'rename', 'delete'] : ['read'] }), { status: 200 })),
  );
}

beforeEach(() => {
  resetInfo();
  listings.clear(); // the stubs answer every request with `info`, which is no listing to reuse
  history.replaceState(null, '', '/');
  syncRoute();
});
afterEach(() => {
  document.title = '';
  setSingleForTest(false);
  vi.unstubAllGlobals();
});

const openMore = () => {
  fireEvent.click(screen.getByRole('button', { name: 'More' }));
  flush();
};

describe('crumbs', () => {
  it('links folders, and the viewed file for the last crumb', () => {
    expect(crumbs('/a b/c/')).toEqual([
      { name: 'a b', href: '/a%20b/' },
      { name: 'c', href: '/a%20b/c/' },
    ]);
    expect(crumbs('/a/f#1.png')).toEqual([
      { name: 'a', href: '/a/' },
      { name: 'f#1.png', href: '/a/f%231.png?view' },
    ]);
    expect(crumbs('/')).toEqual([]);
  });
});

describe('App shell', () => {
  it('renders the header, breadcrumbs and the browser in browse mode', () => {
    stub(false);
    history.replaceState(null, '', '/pics/2024/');
    syncRoute();
    flush();
    const { container } = render(() => <App />);
    expect(screen.getByRole('navigation', { name: 'Breadcrumb' })).toBeInTheDocument();
    expect(screen.getByText('2024')).toHaveAttribute('aria-current', 'page');
    expect(container.querySelector('[data-browser]')).not.toBeNull();
    expect(container.querySelector('[data-viewer-frame]')).toBeNull();
    expect(screen.getByLabelText('Share')).toBeInTheDocument();
  });

  it('renders the viewer over the browser in view mode', () => {
    stub(false);
    history.replaceState(null, '', '/pics/a.png?view');
    syncRoute();
    flush();
    const { container } = render(() => <App />);
    expect(container.querySelector('[data-browser]')).not.toBeNull();
    expect(container.querySelector('[data-viewer-frame]')).not.toBeNull();
  });

  it('hides its header while a file is viewed, and brings it back for the folder', () => {
    stub(false);
    history.replaceState(null, '', '/pics/a.png?view');
    syncRoute();
    flush();
    const { container } = render(() => <App />);
    expect(container.querySelector('.hdr')).toBeNull();
    history.replaceState(null, '', '/pics/');
    syncRoute();
    flush();
    expect(container.querySelector('.hdr')).not.toBeNull();
  });

  it('the theme toggle cycles the mode', () => {
    stub(false);
    localStorage.clear();
    const { container } = render(() => <App />);
    const btn = screen.getByLabelText(/^Theme:/);
    expect(btn).toHaveAttribute('aria-label', 'Theme: system');
    btn.click();
    flush();
    expect(screen.getByLabelText(/^Theme:/)).toHaveAttribute('aria-label', 'Theme: light');
    expect(container.ownerDocument.documentElement).toHaveAttribute('data-theme', 'light');
    localStorage.clear();
  });

  it('mounts the write layer only when the server is writable', async () => {
    stub(false);
    const a = render(() => <App />);
    await vi.waitFor(() => expect(fetch).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 0));
    flush();
    expect(a.container.querySelector('[data-write]')).toBeNull();
    a.unmount();

    resetInfo();
    listings.clear(); // the first render cached its listing, and `can` comes from it
    stub(true);
    const b = render(() => <App />);
    await vi.waitFor(() => expect(b.container.querySelector('[data-write]')).not.toBeNull());
  });

  describe('header title', () => {
    function stubTitle(title?: string, extra: object = {}) {
      vi.stubGlobal(
        'fetch',
        vi.fn(
          async () =>
            new Response(JSON.stringify({ ...info, can: ['read'], ...(title === undefined ? {} : { title }), ...extra }), {
              status: 200,
            }),
        ),
      );
    }

    it('shows serv when info has no title and the document has none', async () => {
      stubTitle();
      const { container } = render(() => <App />);
      // The label is `serv` before info loads too, so wait until info has really loaded.
      await vi.waitFor(() => expect(currentInfo()?.rootName).toBe('r'));
      await new Promise((r) => setTimeout(r, 0));
      flush();
      expect(container.querySelector('.brand')?.textContent).toBe('serv');
      expect(container.querySelector('.brand span')).not.toHaveAttribute('title');
    });

    it('shows the title once info has loaded, with the full text as a tooltip', async () => {
      stubTitle('Family photos');
      const { container } = render(() => <App />);
      await vi.waitFor(() => expect(container.querySelector('.brand')?.textContent).toBe('Family photos'));
      expect(container.querySelector('.brand span')).toHaveAttribute('title', 'Family photos');
    });

    it("shows the document's title on the first render, before info resolves", () => {
      document.title = 'Family photos';
      vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>(() => {})));
      const { container } = render(() => <App />);
      expect(container.querySelector('.brand')?.textContent).toBe('Family photos');
    });

    it('renders the title as text, never as HTML', async () => {
      stubTitle('<b>x</b>');
      const { container } = render(() => <App />);
      await vi.waitFor(() => expect(container.querySelector('.brand')?.textContent).toBe('<b>x</b>'));
      expect(container.querySelector('.brand b')).toBeNull();
    });

    it('shows the title in single-file mode, on the unlinked brand', async () => {
      setSingleForTest(true);
      const file = {
        name: 'r.txt',
        path: '/r.txt',
        kind: 'text',
        mime: 'text/plain',
        size: 10,
        mtime: 0,
        isDir: false,
        isSymlink: false,
        hidden: false,
      };
      stubTitle('Family photos', { rootName: 'r.txt', file });
      history.replaceState(null, '', '/r.txt?view');
      syncRoute();
      flush();
      const { container } = render(() => <App />);
      await vi.waitFor(() => expect(container.querySelector('.brand')?.textContent).toBe('Family photos'));
      expect(container.querySelector('a.brand')).toBeNull();
    });
  });
});

describe('header account', () => {
  function stubAccount(extra: { user: string | null; signIn: string | null }) {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(JSON.stringify({ ...info, ...extra, can: ['read'] }), { status: 200 })),
    );
  }

  async function renderAccount(url: string, extra: { user: string | null; signIn: string | null }) {
    stubAccount(extra);
    history.replaceState(null, '', url);
    syncRoute();
    flush();
    const r = render(() => <App />);
    await vi.waitFor(() => expect(fetch).toHaveBeenCalled());
    await new Promise((res) => setTimeout(res, 0));
    flush();
    return r;
  }

  const anon = { user: null, signIn: '/__serv?login' };

  it('shows "Sign in" before the theme toggle, with next for the browsed folder', async () => {
    const { container } = await renderAccount('/pics/2024/', anon);
    const link = screen.getByRole('link', { name: 'Sign in' });
    expect(link).toHaveAttribute('href', '/__serv?login&next=%2Fpics%2F2024%2F');
    expect(link).toHaveClass('btn');
    expect(link.querySelector('svg.i')).not.toBeNull();
    expect(link.querySelector('.hide-sm')).toHaveTextContent('Sign in');
    expect(link.parentElement).toBe(container.querySelector('.hdr-top .actions'));
    expect(link.nextElementSibling).toBe(screen.getByLabelText(/^Theme:/));
    expect(container.querySelector('.who')).toBeNull();
  });

  it('carries the viewed file in next', async () => {
    await renderAccount('/pics/a b.png?view', anon);
    openMore();
    expect(screen.getByRole('link', { name: 'Sign in' })).toHaveAttribute(
      'href',
      '/__serv?login&next=%2Fpics%2Fa%2520b.png%3Fview',
    );
  });

  it('follows the route as it changes', async () => {
    await renderAccount('/pics/', anon);
    expect(screen.getByRole('link', { name: 'Sign in' })).toHaveAttribute('href', '/__serv?login&next=%2Fpics%2F');
    history.pushState(null, '', '/docs/a%20b/');
    syncRoute();
    flush();
    await vi.waitFor(() =>
      expect(screen.getByRole('link', { name: 'Sign in' })).toHaveAttribute(
        'href',
        '/__serv?login&next=%2Fdocs%2Fa%2520b%2F',
      ),
    );
  });

  it('leaves the sign-in link to the browser, not the router', async () => {
    await renderAccount('/pics/', anon);
    const link = screen.getByRole('link', { name: 'Sign in' });
    let prevented: boolean | undefined;
    // The router listens on `document`; this runs after it, and stops jsdom's own navigation.
    const onClick = (e: Event) => {
      prevented = e.defaultPrevented;
      e.preventDefault();
    };
    window.addEventListener('click', onClick);
    link.click();
    window.removeEventListener('click', onClick);
    expect(prevented).toBe(false);
    expect(location.pathname).toBe('/pics/');
  });

  it('shows the signed-in name as plain text, with the full name in the title', async () => {
    const { container } = await renderAccount('/', { user: 'alice', signIn: null });
    const who = container.querySelector('.who');
    expect(who).not.toBeNull();
    expect(who).toHaveAttribute('title', 'Signed in as alice');
    expect(who).toHaveAttribute('aria-label', 'Signed in as alice');
    expect(who).toHaveTextContent('alice');
    expect(who?.querySelector('svg.i')).not.toBeNull();
    expect(who?.closest('a, button')).toBeNull();
    expect(screen.queryByRole('link', { name: 'Sign in' })).toBeNull();
  });

  it('shows neither with no users', async () => {
    const { container } = await renderAccount('/', { user: null, signIn: null });
    expect(screen.queryByRole('link', { name: 'Sign in' })).toBeNull();
    expect(container.querySelector('.who')).toBeNull();
  });

  it('still renders in single-file mode', async () => {
    setSingleForTest(true);
    const file = { name: 'r.txt', path: '/r.txt', kind: 'text', mime: 'text/plain', size: 10, mtime: 0, isDir: false, isSymlink: false, hidden: false };
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(JSON.stringify({ ...info, ...anon, can: ['read'], file }), { status: 200 })),
    );
    history.replaceState(null, '', '/r.txt?view');
    syncRoute();
    flush();
    const { container } = render(() => <App />);
    await vi.waitFor(() => expect(container.querySelector('[data-viewer-frame]')).not.toBeNull());
    await new Promise((res) => setTimeout(res, 0));
    flush();
    openMore();
    expect(screen.getByRole('link', { name: 'Sign in' })).toHaveAttribute('href', '/__serv?login&next=%2Fr.txt%3Fview');
  });
});

describe('header search trigger', () => {
  afterEach(() => resetSearch());

  it('sits in the top row between the breadcrumbs and the actions, and opens the search palette', () => {
    stub(false);
    const { container } = render(() => <App />);
    const btn = screen.getByRole('button', { name: 'Search this folder' });
    expect(btn.querySelector('kbd')).toHaveTextContent('/');
    expect(btn.parentElement).toBe(container.querySelector('.hdr-top'));
    expect(btn.previousElementSibling).toBe(container.querySelector('.hdr-top .crumbs'));
    expect(btn.nextElementSibling).toBe(container.querySelector('.hdr-top .actions'));
    expect(screen.queryByRole('dialog', { name: 'Search' })).toBeNull();
    btn.click();
    flush();
    expect(screen.getByRole('dialog', { name: 'Search' })).toBeInTheDocument();
  });
});

describe('single-file mode', () => {
  const file = {
    name: 'r.txt',
    path: '/r.txt',
    kind: 'text',
    mime: 'text/plain',
    size: 10,
    mtime: 0,
    isDir: false,
    isSymlink: false,
    hidden: false,
  };

  function stubSingle() {
    const fn = vi.fn(
      async () =>
        new Response(JSON.stringify({ ...info, rootName: 'r.txt', can: ['read'], file }), { status: 200 }),
    );
    vi.stubGlobal('fetch', fn);
    return fn;
  }

  it('renders only the viewer: no browser, search, write layer, home link or brand link', async () => {
    setSingleForTest(true);
    const fn = stubSingle();
    history.replaceState(null, '', '/r.txt?view');
    syncRoute();
    flush();
    const { container } = render(() => <App />);
    await new Promise((r) => setTimeout(r, 0));
    flush();
    expect(container.querySelector('[data-viewer-frame]')).not.toBeNull();
    expect(container.querySelector('[data-browser]')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Search this folder' })).toBeNull();
    expect(container.querySelector('[data-write]')).toBeNull();
    expect(screen.queryByLabelText('Root')).toBeNull();
    expect(container.querySelector('a.brand')).toBeNull();
    expect(container.querySelector('.brand')).not.toBeNull();
    expect(container.querySelector('.hdr')).toBeNull();
    expect(screen.queryByRole('navigation', { name: 'Breadcrumb' })).toBeNull();
    expect(container.querySelector('[data-name]')).toHaveTextContent('r.txt');
    expect(screen.getByLabelText('Share')).toBeInTheDocument();
    const urls = fn.mock.calls.map((c) => String((c as unknown[])[0]));
    expect(urls.some((u) => u.includes('/__serv/api/list'))).toBe(false);
  });

  async function renderAt(url: string) {
    setSingleForTest(true);
    stubSingle();
    history.replaceState(null, '', url);
    syncRoute();
    flush();
    const r = render(() => <App />);
    await vi.waitFor(() => expect(r.container.querySelector('[data-stray], [data-viewer-frame]')).not.toBeNull());
    await new Promise((res) => setTimeout(res, 0));
    flush();
    return r;
  }

  it.each(['/docs/', '/other.md?view', '/docs/?view', '/nope'])(
    'a route outside the file (%s) says serv shares only that file, with a way back',
    async (url) => {
      const { container } = await renderAt(url);
      expect(container.querySelector('[data-stray]')).not.toBeNull();
      expect(container.querySelector('.hdr .brand')).not.toBeNull();
      expect(screen.getByRole('heading', { name: 'serv is sharing only r.txt' })).toBeInTheDocument();
      expect(screen.getByRole('link', { name: 'Back to r.txt' })).toHaveAttribute('href', '/r.txt?view');
      expect(container.querySelector('[data-viewer-frame]')).toBeNull();
      expect(container.querySelector('[data-browser]')).toBeNull();
      expect(screen.queryByLabelText('Download folder')).toBeNull();
      expect(screen.queryByLabelText('Share')).toBeNull();
      expect(screen.queryByRole('navigation', { name: 'Breadcrumb' })).toBeNull();
    },
  );

  it('the way back returns to the file viewer', async () => {
    const { container } = await renderAt('/docs/');
    screen.getByRole('link', { name: 'Back to r.txt' }).click();
    await vi.waitFor(() => expect(container.querySelector('[data-viewer-frame]')).not.toBeNull());
    expect(container.querySelector('[data-stray]')).toBeNull();
    expect(screen.getByLabelText('Share')).toBeInTheDocument();
    expect(container.querySelector('[data-name]')).toHaveTextContent('r.txt');
  });

  it('the file itself is not a stray route', async () => {
    const { container } = await renderAt('/r.txt?view');
    expect(container.querySelector('[data-stray]')).toBeNull();
    expect(container.querySelector('[data-viewer-frame]')).not.toBeNull();
  });

  it('shows no stray page before info says which file is served', () => {
    setSingleForTest(true);
    history.replaceState(null, '', '/docs/');
    syncRoute();
    expect(stray()).toBeNull();
  });

  it('folder mode never shows the stray page', async () => {
    stub(false);
    history.replaceState(null, '', '/docs/');
    syncRoute();
    const { container } = render(() => <App />);
    await new Promise((r) => setTimeout(r, 0));
    flush();
    expect(container.querySelector('[data-stray]')).toBeNull();
    expect(container.querySelector('[data-browser]')).not.toBeNull();
  });

  it('folder mode still links home and the brand', () => {
    stub(false);
    const { container } = render(() => <App />);
    expect(screen.getByLabelText('Root')).toBeInTheDocument();
    expect(container.querySelector('a.brand')).not.toBeNull();
  });
});
