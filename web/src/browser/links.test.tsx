import { render } from '@solidjs/testing-library';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Grid } from './Grid';
import { List } from './List';
import type { Entry } from '../api/types';
import { entry, fakeLayout, resetAll, settle } from './testutil';
import type { ViewProps } from './shared';

let restoreLayout: () => void;
beforeEach(() => {
  resetAll();
  restoreLayout = fakeLayout();
});
afterEach(() => {
  restoreLayout();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const D = '/d/';

function props(entries: Entry[]): ViewProps {
  return {
    entries: () => entries,
    cursorIndex: () => -1,
    isSelected: () => false,
    selecting: () => false,
    multiple: () => false,
    allChecked: () => 'false',
    toggleAll: () => {},
    select: () => {},
    toggle: () => {},
    selectTo: () => {},
    contextSelect: () => {},
    pressSelect: () => {},
    menu: () => {},
    open: () => {},
    bind: () => {},
  };
}

const views = [
  ['list', (p: ViewProps) => <List {...p} />],
  ['grid', (p: ViewProps) => <Grid {...p} />],
] as const;

describe.each(views)('link mark in the %s view', (_name, view) => {
  async function mount(e: Entry) {
    const r = render(() => view(props([e])));
    await settle();
    return r.container;
  }

  it('shows the icon and the target', async () => {
    const c = await mount(entry(D, 'link.txt', 'text', { isSymlink: true, linkTarget: '/real/file.txt' }));
    const lt = c.querySelector('.lt');
    expect(lt?.querySelector('svg')).not.toBeNull();
    expect(lt?.textContent).toBe('/real/file.txt');
    expect(lt?.getAttribute('title')).toBe('Link to /real/file.txt');
    expect(lt?.querySelector('[role=img]')?.getAttribute('aria-label')).toBe('Symbolic link');
  });

  it('shows only the icon when the target is withheld', async () => {
    const c = await mount(entry(D, 'link.txt', 'text', { isSymlink: true }));
    const lt = c.querySelector('.lt');
    expect(lt?.querySelector('svg')).not.toBeNull();
    expect(lt?.textContent).toBe('');
    expect(lt?.querySelector('[role=img]')?.getAttribute('aria-label')).toBe('Symbolic link');
  });

  it('renders no mark for a plain entry', async () => {
    const c = await mount(entry(D, 'plain.txt'));
    expect(c.querySelector('.lt')).toBeNull();
  });

  it('keeps the name anchor on the entry itself', async () => {
    const c = await mount(entry(D, 'link.txt', 'text', { isSymlink: true, linkTarget: '/real/file.txt' }));
    const a = c.querySelector('a');
    expect(a?.getAttribute('href')).toContain('link.txt');
    expect(a?.getAttribute('href')).not.toContain('real');
  });

  it('keeps the mark out of the name anchor so it is never clipped', async () => {
    const c = await mount(entry(D, 'link.txt', 'text', { isSymlink: true, linkTarget: '/real/file.txt' }));
    const a = c.querySelector('a');
    const lt = c.querySelector('.lt');
    expect(a?.contains(lt ?? null)).toBe(false);
    expect(a?.textContent).toBe('link.txt');
    if (_name === 'list') {
      expect(lt?.previousElementSibling).toBe(a);
      expect(a?.parentElement?.classList.contains('nml')).toBe(true);
    }
  });

  it('renders a target holding markup as text', async () => {
    const t = '/<b>bold</b>.txt';
    const c = await mount(entry(D, 'link.txt', 'text', { isSymlink: true, linkTarget: t }));
    const lt = c.querySelector('.lt');
    expect(lt?.querySelector('b')).toBeNull();
    expect(lt?.textContent).toBe(t);
  });
});
