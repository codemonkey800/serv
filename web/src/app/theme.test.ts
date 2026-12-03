import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createTheme, THEME_KEY, type Theme } from './theme';

type Listener = (e: { matches: boolean }) => void;

function stubMatchMedia(initial: boolean) {
  let matches = initial;
  const listeners = new Set<Listener>();
  vi.stubGlobal('matchMedia', (q: string) => ({
    get matches() {
      return matches;
    },
    media: q,
    addEventListener: (_: string, l: Listener) => listeners.add(l),
    removeEventListener: (_: string, l: Listener) => listeners.delete(l),
  }));
  return {
    set(v: boolean) {
      matches = v;
      listeners.forEach((l) => l({ matches: v }));
    },
    listeners,
  };
}

const attr = () => document.documentElement.getAttribute('data-theme');

describe('theme', () => {
  let t: Theme | undefined;
  beforeEach(() => {
    localStorage.clear();
    document.documentElement.removeAttribute('data-theme');
  });
  afterEach(() => {
    t?.dispose();
    t = undefined;
    vi.unstubAllGlobals();
  });

  it('defaults to system and follows matchMedia live', () => {
    const mm = stubMatchMedia(false);
    t = createTheme();
    flush();
    expect(t.mode()).toBe('system');
    expect(t.resolved()).toBe('light');
    expect(attr()).toBe('light');

    mm.set(true);
    flush();
    expect(t.resolved()).toBe('dark');
    expect(attr()).toBe('dark');

    mm.set(false);
    flush();
    expect(t.resolved()).toBe('light');
  });

  it('starts dark when the system is dark', () => {
    stubMatchMedia(true);
    t = createTheme();
    flush();
    expect(t.resolved()).toBe('dark');
    expect(attr()).toBe('dark');
  });

  it('an explicit mode ignores the system and persists', () => {
    const mm = stubMatchMedia(false);
    t = createTheme();
    t.setMode('dark');
    flush();
    expect(t.resolved()).toBe('dark');
    expect(attr()).toBe('dark');
    expect(localStorage.getItem(THEME_KEY)).toBe('dark');

    mm.set(false);
    mm.set(true);
    t.setMode('light');
    flush();
    expect(t.resolved()).toBe('light');
    expect(localStorage.getItem(THEME_KEY)).toBe('light');
  });

  it('restores the saved mode', () => {
    stubMatchMedia(false);
    localStorage.setItem(THEME_KEY, 'dark');
    t = createTheme();
    flush();
    expect(t.mode()).toBe('dark');
    expect(attr()).toBe('dark');
  });

  it('ignores a junk saved value', () => {
    stubMatchMedia(false);
    localStorage.setItem(THEME_KEY, 'purple');
    t = createTheme();
    flush();
    expect(t.mode()).toBe('system');
  });

  it('cycles system, light, dark', () => {
    stubMatchMedia(false);
    t = createTheme();
    t.cycle();
    flush();
    expect(t.mode()).toBe('light');
    t.cycle();
    flush();
    expect(t.mode()).toBe('dark');
    t.cycle();
    flush();
    expect(t.mode()).toBe('system');
  });

  it('stops listening after dispose', () => {
    const mm = stubMatchMedia(false);
    t = createTheme();
    expect(mm.listeners.size).toBe(1);
    t.dispose();
    t = undefined;
    expect(mm.listeners.size).toBe(0);
  });
});

describe('theme-boot.js', () => {
  it('sets data-theme before the app loads', async () => {
    const { readFileSync } = await import('node:fs');
    // Vitest runs with web/ as the working directory.
    const src = readFileSync('public/theme-boot.js', 'utf8');
    const run = () => new Function(src)();
    document.documentElement.removeAttribute('data-theme');

    stubMatchMedia(true);
    localStorage.removeItem(THEME_KEY);
    run();
    expect(attr()).toBe('dark');

    localStorage.setItem(THEME_KEY, 'light');
    run();
    expect(attr()).toBe('light');

    localStorage.setItem(THEME_KEY, 'dark');
    run();
    expect(attr()).toBe('dark');
    vi.unstubAllGlobals();
    localStorage.clear();
  });
});
