// Stacking order between the header, its popovers, the viewer frame and modal scrims.
// jsdom does no layout, so this checks cascaded values from base.css and what the bundle puts after
// it: share.css, which states `.menu` again, and search.css.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

const read = (file: string) => readFileSync(join(import.meta.dirname, file), 'utf8');
const css = read('base.css') + read('../share/share.css') + read('../search/search.css');
let style: HTMLStyleElement;

function z(sel: string): number {
  const v = getComputedStyle(document.querySelector(sel)!).zIndex;
  return v === 'auto' || v === '' ? 0 : Number(v);
}

beforeEach(() => {
  style = document.createElement('style');
  style.textContent = css;
  document.head.append(style);
});
afterEach(() => {
  style.remove();
  document.body.innerHTML = '';
});

// Same shape as App.tsx: the header and <main> are siblings, and what covers a folder lives in <main>.
const shell = (menu: boolean) => `
  <div class="app">
    <header class="hdr"><div class="hdr-top"><div class="actions"><div class="pop">
      ${menu ? '<div class="menu share" role="dialog"></div>' : ''}
    </div></div></div></header>
    <main class="main"><div class="vframe"></div></main>
    <div class="scrim"></div>
  </div>`;

describe('header stacking', () => {
  it('puts an open header popover above everything in <main>', () => {
    document.body.innerHTML = shell(true);
    // .main has no z-index, so .vframe competes with .hdr in the same stacking context.
    expect(getComputedStyle(document.querySelector('.main')!).zIndex).toMatch(/^(auto|)$/);
    expect(z('.hdr')).toBeGreaterThan(z('.vframe'));
  });

  it('keeps the closed header under modal scrims', () => {
    document.body.innerHTML = shell(false);
    expect(z('.hdr')).toBeLessThan(z('.scrim'));
    expect(z('.hdr')).toBeLessThan(z('.vframe'));
  });
});

describe('context menu stacking', () => {
  it('puts a menu and its sheet over the search palette and dialogs, under toasts', () => {
    document.body.innerHTML = `
      <div class="app">
        <div class="pal-wrap"></div>
        <div class="scrim"></div>
        <div class="menu cmenu" role="menu"></div>
        <div class="sheet-scrim"><div class="menu cmenu sheet" role="menu"></div></div>
        <div class="toasts"></div>
      </div>`;
    for (const menu of ['.cmenu', '.sheet-scrim']) {
      expect(z(menu)).toBeGreaterThan(z('.pal-wrap'));
      expect(z(menu)).toBeGreaterThan(z('.scrim'));
      expect(z(menu)).toBeLessThan(z('.toasts'));
    }
  });
});

describe('context menu placement', () => {
  it('stays a fixed popover that only its inline left and top place', () => {
    document.body.innerHTML = '<div class="app"><div class="menu cmenu" role="menu"></div></div>';
    const style = getComputedStyle(document.querySelector('.cmenu')!);
    expect(style.position).toBe('fixed');
    // A `right` of 0 beside an inline `left` stretches the menu across the screen.
    expect(style.right).toBe('auto');
  });
});
