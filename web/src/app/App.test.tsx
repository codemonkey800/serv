import { render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { listings } from '../api/cache';
import { resetInfo } from '../api/info';
import { resetSearch } from '../search';
import { App, crumbs } from './App';
import { syncRoute } from './router';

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
};

function stub(writable: boolean) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async () => new Response(JSON.stringify({ ...info, writable, can: writable ? ['read', 'upload', 'mkdir', 'rename', 'delete'] : ['read'] }), { status: 200 })),
  );
}

beforeEach(() => {
  resetInfo();
  history.replaceState(null, '', '/');
  syncRoute();
});
afterEach(() => vi.unstubAllGlobals());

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
