import { fireEvent, render, screen } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Breadcrumbs, crumbs, foldCount } from './crumbs';

describe('foldCount', () => {
  it('folds nothing when the whole path fits', () => {
    expect(foldCount(100, 20, 10, [40, 40])).toBe(0);
    expect(foldCount(20, 20, 10, [])).toBe(0);
  });

  it('folds from the root until the rest fits, counting the dots', () => {
    expect(foldCount(99, 20, 10, [40, 40])).toBe(1);
    expect(foldCount(110, 20, 10, [40, 40, 40, 40])).toBe(2);
    expect(foldCount(109, 20, 10, [40, 40, 40, 40])).toBe(3);
  });

  it('never folds the last folder, however narrow the row', () => {
    expect(foldCount(5, 20, 10, [40, 40, 400])).toBe(2);
    expect(foldCount(5, 20, 10, [400])).toBe(0);
  });
});

describe('Breadcrumbs', () => {
  let room = 0;
  beforeEach(() => {
    // jsdom does no layout: every measured piece is 50 wide in a row of `room`.
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(() => room);
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({ width: 50 } as DOMRect);
  });
  afterEach(() => vi.restoreAllMocks());

  const shown = (c: HTMLElement) =>
    [...c.querySelectorAll('.crumbs > a, .crumb-fold > button')].map((e) => e.textContent || 'home');

  it('shows the whole path when there is room', () => {
    room = 1000;
    const { container } = render(() => <Breadcrumbs items={crumbs('/a/b/c/d/')} home current />);
    flush();
    expect(shown(container)).toEqual(['home', 'a', 'b', 'c', 'd']);
  });

  it('folds the middle into a button that lists the folders as links', () => {
    room = 200;
    const { container } = render(() => <Breadcrumbs items={crumbs('/a/b/c/d/')} home current />);
    flush();
    expect(shown(container)).toEqual(['home', '…', 'c', 'd']);
    expect(screen.getByText('d')).toHaveAttribute('aria-current', 'page');
    const btn = screen.getByRole('button', { name: 'Show hidden folders' });
    fireEvent.click(btn);
    flush();
    expect(screen.getAllByRole('menuitem').map((a) => [a.textContent, a.getAttribute('href')])).toEqual([
      ['a', '/a/'],
      ['b', '/a/b/'],
    ]);
    const seen = vi.fn();
    window.addEventListener('keydown', seen);
    fireEvent.keyDown(document.body, { key: 'Escape' });
    window.removeEventListener('keydown', seen);
    flush();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(seen).not.toHaveBeenCalled();
    expect(btn).toHaveFocus();
  });

  it('keeps the current folder in the narrowest row, and unfolds for a shorter path', () => {
    room = 10;
    const [p, setP] = createSignal('/a/b/c/d/');
    const { container } = render(() => <Breadcrumbs items={crumbs(p())} home current />);
    flush();
    expect(shown(container)).toEqual(['home', '…', 'd']);
    setP('/a/');
    flush();
    expect(shown(container)).toEqual(['home', 'a']);
  });
});
